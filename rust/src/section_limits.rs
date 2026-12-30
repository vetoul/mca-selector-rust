//! Read the build range alongside structure starts during the existing scan.
//! A lighting row just outside a world must never displace real destination
//! terrain when an open-ended section range shifts back into the world.
use crate::{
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

#[derive(Deserialize)]
struct Level {
    #[serde(alias = "Structures")]
    structures: Option<RawPoints>,
    #[serde(rename = "yPos")]
    origin: Option<i32>,
    #[serde(rename = "PostProcessing")]
    rows: Option<Vec<IgnoredAny>>,
}

#[derive(Deserialize)]
struct Chunk {
    #[serde(rename = "DataVersion")]
    version: Option<i32>,
    #[serde(rename = "Level")]
    level: Option<Level>,
    #[serde(alias = "Structures")]
    structures: Option<RawPoints>,
    #[serde(rename = "yPos")]
    origin: Option<i32>,
    #[serde(rename = "PostProcessing")]
    rows: Option<Vec<IgnoredAny>>,
}

pub(super) struct Input {
    pub starts: BTreeMap<String, Value>,
    pub range: Option<Range<i32>>,
}

impl Input {
    pub fn read(bytes: &[u8]) -> Result<Self> {
        let chunk: Chunk = fastnbt::from_bytes(bytes)?;
        let (structures, origin, rows) = match chunk.level {
            Some(level) => (
                level.structures.or(chunk.structures),
                level.origin,
                level.rows,
            ),
            None => (chunk.structures, chunk.origin, chunk.rows),
        };
        let range = match (chunk.version, origin, rows) {
            (Some(2834..), Some(y), Some(rows)) if !rows.is_empty() => {
                Some(crate::heights::SavedSections::checked_range(y, rows.len())?)
            }
            _ => None,
        };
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
