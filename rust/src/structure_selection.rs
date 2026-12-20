//! Expand a selection along verified structure references. Read every
//! generated terrain record once, including starts in proto-chunks.
//! Nothing here can apply an edit or silently broaden an existing edit.
#[path = "structure_components.rs"]
mod components;

use super::{Root, Start, canonical, packed};
use crate::{
    query::Progress,
    region::Reader,
    selection::{Region, Selection},
    world::World,
};
use anyhow::{Context, Result, ensure};
use fastnbt::LongArray;
use rayon::prelude::*;
use serde::Deserialize;
use std::collections::{BTreeMap, HashSet};

#[derive(Deserialize)]
struct Links {
    #[serde(alias = "Starts")]
    starts: Option<BTreeMap<String, Start>>,
    #[serde(rename = "References", alias = "references")]
    references: Option<BTreeMap<String, LongArray>>,
}

#[derive(Default)]
#[cfg_attr(test, derive(Clone))]
struct Family {
    starts: HashSet<i64>,
    references: Vec<(i64, i64)>,
}
#[derive(Default)]
#[cfg_attr(test, derive(Clone))]
struct Index(BTreeMap<String, Family>);

fn check(progress: &Progress) -> Result<()> {
    ensure!(!progress.cancelled(), "Structure scan cancelled");
    Ok(())
}

impl Index {
    fn add(&mut self, data: &[u8], here: i64) -> Result<()> {
        let root: Root<Links> = fastnbt::from_bytes(data)?;
        let Some(tags) = root.level.and_then(|b| b.structures).or(root.structures) else {
            return Ok(());
        };
        // Join on the container key, not the internal generator ID.
        // Different village variants can share that ID.
        for (name, start) in tags.starts.unwrap_or_default() {
            if start
                .id
                .as_deref()
                .is_some_and(|id| !id.is_empty() && id != "INVALID")
            {
                self.0
                    .entry(canonical(&name))
                    .or_default()
                    .starts
                    .insert(here);
            }
        }
        for (name, mut refs) in tags.references.unwrap_or_default() {
            if refs.is_empty() {
                continue;
            }
            // Collapse repeated IDs before allocating graph storage.
            refs.sort_unstable();
            let pairs = &mut self.0.entry(canonical(&name)).or_default().references;
            for run in refs.chunk_by(|a, b| a == b) {
                if run[0] != here {
                    pairs.push((here, run[0]));
                }
            }
        }
        Ok(())
    }
    fn region(world: &World, r: Region, progress: &Progress) -> Result<Self> {
        check(progress)?;
        let mut index = Self::default();
        let mut file = Reader::open(&world.layers.region, r)?;
        ensure!(
            file.mask == world.regions[&r],
            "Region changed. Reload the world first."
        );
        let (mut buf, mut data) = (Vec::new(), Vec::new());
        for slot in file.scan_order(file.mask) {
            check(progress)?;
            let (_, bytes) = file.decode_view(slot, &mut buf, &mut data)?;
            index
                .add(bytes, packed(r.chunk(slot)))
                .with_context(|| format!("Invalid structures in slot {slot}"))?;
        }
        progress.finish_region();
        Ok(index)
    }
    fn merge(mut self, other: Self) -> Self {
        for (key, mut family) in other.0 {
            let dest = self.0.entry(key).or_default();
            dest.starts.extend(family.starts);
            dest.references.append(&mut family.references);
        }
        self
    }
    // Sparse inputs use a compact edge list, which also serves as a
    // reference traversal for the dense component algorithm.
    fn expand(self, seed: &Selection, progress: &Progress) -> Result<Selection> {
        let mut edges = Vec::new();
        for family in self.0.into_values() {
            check(progress)?;
            // A dangling reference must not pull an unrelated chunk into
            // the selection, even if another structure starts there.
            for (i, (from, to)) in family.references.into_iter().enumerate() {
                if i % 4096 == 0 {
                    check(progress)?;
                }
                if family.starts.contains(&to) {
                    edges.extend([(from, to), (to, from)]);
                }
            }
        }
        check(progress)?;
        edges.par_sort_unstable();
        edges.dedup();
        check(progress)?;
        let mut selected = seed.clone();
        let mut frontier = Vec::new();
        // Adjacent entries with the same source form one adjacency list.
        // Keep the graph flat and use the result mask as the visited set.
        for group in edges.chunk_by(|a, b| a.0 == b.0) {
            let from = group[0].0;
            if seed.contains(from as i32, (from >> 32) as i32) {
                frontier.push(from);
            }
        }
        while let Some(chunk) = frontier.pop() {
            check(progress)?;
            let first = edges.partition_point(|e| e.0 < chunk);
            for &(from, to) in &edges[first..] {
                if from != chunk {
                    break;
                }
                let (x, z) = (to as i32, (to >> 32) as i32);
                if !selected.contains(x, z) {
                    selected.set(x, z, true);
                    frontier.push(to);
                }
            }
        }
        check(progress)?;
        Ok(selected)
    }
}

/// Return the original mask plus the connected components it touches.
/// No assumptions about a structure's radius or bounding boxes are needed.
pub fn include_connected(
    world: &World,
    seed: &Selection,
    progress: &Progress,
) -> Result<Selection> {
    check(progress)?;
    let count = world.count_selected(seed);
    if count == 0 || count == world.count {
        return Ok(seed.clone());
    }
    let index = world
        .regions
        .par_iter()
        .map(|(&r, _)| {
            Index::region(world, r, progress).with_context(|| format!("Reading {}", r.name()))
        })
        .try_reduce(Index::default, |a, b| Ok(a.merge(b)))?;
    index.connected(&world.regions, seed, progress)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::region::{Writer, encode};
    use fastnbt::{Value, nbt};
    fn record(tags: Value) -> Result<Vec<u8>> {
        encode(&fastnbt::to_bytes(&tags)?)
    }

    #[test]
    fn follows_overlapping_starts_across_negative_coordinates_and_legacy_layers() -> Result<()> {
        // The village spans A, B and C. The stronghold spans C and D.
        // E references an invalid start. F points to the wrong structure.
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path().join("region");
        std::fs::create_dir(&dir)?;
        let a = packed((-1, -1));
        let c = packed((1, 0));
        let mut negative = Writer::create(&dir.join(Region(-1, -1).name()))?;
        negative.push(
            1023,
            1,
            &record(nbt!({"Level":{"Structures":{"Starts":{
                "Village":{"id":"Village"},"Fortress":{"id":"INVALID"}
            }}}}))?,
        )?;
        negative.finish()?;
        let mut positive = Writer::create(&dir.join(Region(0, 0).name()))?;
        let records = [
            nbt!({"structures":{"References":{"minecraft:village":LongArray::new(vec![a,a])}}}),
            nbt!({"structures":{"starts":{"stronghold":{"id":"minecraft:stronghold"}},"References":{"Village":LongArray::new(vec![a])}}}),
            nbt!({"structures":{"references":{"minecraft:stronghold":LongArray::new(vec![c])}}}),
            nbt!({"structures":{"References":{"Fortress":LongArray::new(vec![a])}}}),
            nbt!({"structures":{"References":{"mod:village":LongArray::new(vec![a])}}}),
        ];
        for (slot, tags) in records.into_iter().enumerate() {
            positive.push(slot, 1, &record(tags)?)?;
        }
        positive.finish()?;
        let w = World::open(tmp.path())?;
        let mut expected = Selection::default();
        for (x, z) in [(-1, -1), (0, 0), (1, 0), (2, 0)] {
            expected.set(x, z, true);
        }
        for (x, z) in [(-1, -1), (0, 0), (1, 0), (2, 0)] {
            let mut seed = Selection::default();
            seed.set(x, z, true);
            let track = Progress::default();
            assert_eq!(include_connected(&w, &seed, &track)?, expected);
            assert_eq!(track.completed(), 2);
        }
        let mut inverted = expected.clone();
        inverted.inverted = true;
        assert_eq!(
            include_connected(&w, &inverted, &Progress::default())?,
            inverted
        );
        inverted.set(2, 0, true);
        let all = include_connected(&w, &inverted, &Progress::default())?;
        assert!(all.inverted && all.regions.is_empty());
        let cancelled = Progress::default();
        cancelled.cancel();
        assert!(include_connected(&w, &expected, &cancelled).is_err());
        Ok(())
    }

    #[test]
    fn invalid_reference_type_aborts_before_changing_the_selection() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path().join("region");
        std::fs::create_dir(&dir)?;
        let mut writer = Writer::create(&dir.join(Region(0, 0).name()))?;
        writer.push(
            0,
            1,
            &record(nbt!({"structures":{"References":{"village":"not a long array"}}}))?,
        )?;
        writer.push(1, 1, &record(nbt!({}))?)?;
        writer.finish()?;
        let world = World::open(tmp.path())?;
        let mut seed = Selection::default();
        seed.set(1, 0, true);
        let result = include_connected(&world, &seed, &Progress::default());
        assert!(result.is_err());
        assert_eq!(world.count_selected(&seed), 1);
        Ok(())
    }
}
