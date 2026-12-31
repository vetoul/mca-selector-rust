//! Read the build range alongside structure starts during the existing scan.
//! A lighting row just outside a world must never displace real destination
//! terrain when an open-ended section range shifts back into the world.
use crate::{
    heights::{SavedSections, Span},
    sections::Sections,
    selection::{Mask, Region},
};
use anyhow::Result;
use fastnbt::Value;
use serde::{Deserialize, de::IgnoredAny};
use std::{
    collections::{BTreeMap, HashMap},
    ops::Range,
};

#[derive(Deserialize)]
struct RawPoints {
    #[serde(alias = "Starts")]
    starts: Option<BTreeMap<String, Value>>,
}

// fastnbt exposes typed arrays as single-entry maps. Borrow the encoded
// integers to distinguish 3D grids from older byte columns without copying
// or decoding thousands of biome IDs during the structure scan.
#[derive(Deserialize)]
struct Biomes<'a> {
    #[serde(borrow, default, rename = "__fastnbt_int_array")]
    integers: &'a [u8],
}

#[derive(Deserialize)]
struct Level<'a> {
    #[serde(borrow, rename = "Biomes")]
    biomes: Option<Biomes<'a>>,
    #[serde(alias = "Structures")]
    structures: Option<RawPoints>,
    #[serde(rename = "yPos")]
    origin: Option<i32>,
    #[serde(rename = "PostProcessing")]
    rows: Option<Vec<IgnoredAny>>,
}

#[derive(Deserialize)]
struct Chunk<'a> {
    #[serde(rename = "DataVersion")]
    version: Option<i32>,
    #[serde(borrow, rename = "Level")]
    level: Option<Level<'a>>,
    #[serde(alias = "Structures")]
    structures: Option<RawPoints>,
    #[serde(rename = "yPos")]
    origin: Option<i32>,
    #[serde(rename = "PostProcessing")]
    rows: Option<Vec<IgnoredAny>>,
}

impl Level<'_> {
    fn build_range(&self, version: i32, bytes: &[u8]) -> Result<Option<Range<i32>>> {
        // Avoid materializing the terrain in the index pass for fixed
        // dimensions. The editing pass still validates the actual tags.
        let cells = self
            .biomes
            .as_ref()
            .map_or(0, |b| b.integers.len() / size_of::<i32>());
        let fixed = matches!(cells, 0 | 1024) || (version < 2203 && cells == 256);
        if version < 2694 && fixed {
            return Ok(Some(SavedSections::checked_range(
                self.origin.unwrap_or(0),
                16,
            )?));
        }
        // A 1.17 grid may have a shifted origin even with exactly 1024
        // cells. Infer it from the untouched terrain and surface map,
        // using the same rules as extraction and heightmap repair.
        Span::read(&fastnbt::from_bytes(bytes)?)?.legacy_range()
    }
}

pub(super) struct Input {
    pub starts: BTreeMap<String, Value>,
    pub range: Option<Range<i32>>,
}

impl Input {
    pub fn read(bytes: &[u8], source: bool) -> Result<Self> {
        let chunk: Chunk<'_> = fastnbt::from_bytes(bytes)?;
        let version = chunk.version.unwrap_or_default();
        let range = if !source {
            // Destination starts use the corresponding *source* limits.
            None
        } else if let Some(level) = &chunk.level
            && version < 2834
        {
            level.build_range(version, bytes)?
        } else {
            let (origin, rows) = match &chunk.level {
                Some(level) => (level.origin, &level.rows),
                None => (chunk.origin, &chunk.rows),
            };
            match (version, origin, rows) {
                (2834.., Some(y), Some(rows)) if !rows.is_empty() => {
                    Some(SavedSections::checked_range(y, rows.len())?)
                }
                _ => None,
            }
        };
        let structures = chunk.level.and_then(|l| l.structures).or(chunk.structures);
        Ok(Self {
            starts: structures.and_then(|s| s.starts).unwrap_or_default(),
            range,
        })
    }
}

// A typical region needs at most one mask. Keep no per-chunk entries for
// ranges already within the build limits.
#[derive(Default)]
pub(super) struct RegionSlices {
    groups: Vec<Group>,
}

struct Group {
    range: Range<i32>,
    clipped: Option<(Mask, Sections)>,
}

impl RegionSlices {
    pub fn source<'a>(
        &'a mut self,
        slot: usize,
        range: Option<Range<i32>>,
        slice: &'a Sections,
    ) -> Result<&'a Sections> {
        let Some(range) = range else { return Ok(slice) };
        let i = match self.groups.iter().position(|group| group.range == range) {
            Some(i) => i,
            None => {
                let clipped = slice.clipped(range.clone())?;
                self.groups.push(Group {
                    range,
                    clipped: clipped.map(|s| (Mask::default(), s)),
                });
                self.groups.len() - 1
            }
        };
        if let Some((mask, clipped)) = &mut self.groups[i].clipped {
            mask.set(slot, true);
            return Ok(clipped);
        }
        Ok(slice)
    }

    pub fn finish(self) -> Option<Vec<(Mask, Sections)>> {
        let entries: Vec<_> = self
            .groups
            .into_iter()
            .filter_map(|group| group.clipped)
            .collect();
        (!entries.is_empty()).then_some(entries)
    }
}

pub(super) type Limits = HashMap<Region, Vec<(Mask, Sections)>>;
