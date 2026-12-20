//! Build all requested maps in one top-down scan. Versioned classification
//! data is generated from Querz/MCA Selector by scripts/heightmaps.py (MIT).
use crate::{
    blocks::{States, name, pack},
    query::get,
};
use anyhow::{Context, Result, bail, ensure};
use fastnbt::Value;
use std::{collections::HashMap, sync::LazyLock};

type Tags = HashMap<String, Value>;
const NAMES: [&str; 5] = [
    "WORLD_SURFACE",
    "OCEAN_FLOOR",
    "MOTION_BLOCKING",
    "MOTION_BLOCKING_NO_LEAVES",
    "LIGHT_BLOCKING",
];

struct Registry {
    versions: Vec<i64>,
    flags: HashMap<&'static str, &'static [u8]>,
}
static TABLE: LazyLock<Registry> = LazyLock::new(|| {
    let mut rows = include_str!("../data/heightmaps.txt").lines();
    let versions: Vec<i64> = rows
        .next()
        .unwrap()
        .split_whitespace()
        .map(|n| n.parse().unwrap())
        .collect();
    let flags = rows
        .map(|line| {
            let (id, v) = line.split_once(' ').unwrap();
            assert_eq!(v.len(), versions.len());
            (id, v.as_bytes())
        })
        .collect();
    Registry { versions, flags }
});

fn sections(tags: &Tags) -> Result<Vec<(i32, States<'_>)>> {
    let mut out = Vec::new();
    if let Some(list) = tags.get("sections").or_else(|| tags.get("Sections")) {
        let Value::List(list) = list else {
            bail!("bad section list")
        };
        for section in list {
            let Value::Compound(s) = section else {
                bail!("bad section")
            };
            if let Some(states) = States::read(s)? {
                let y = i8::try_from(
                    s.get("Y")
                        .and_then(Value::as_i64)
                        .context("missing section Y")?,
                )?;
                out.push((i32::from(y), states));
            }
        }
    }
    out.sort_unstable_by_key(|(y, _)| -y);
    ensure!(
        out.windows(2).all(|pair| pair[0].0 != pair[1].0),
        "duplicate section height"
    );
    Ok(out)
}

// Each bit represents one unresolved heightmap at that column. Once a column
// finds its highest qualifying block for a map, lower layers cannot change it.
fn scan<const N: usize>(
    sections: &[(i32, States<'_>)],
    classify: impl Fn(&Value) -> Result<u8>,
) -> Result<[[Option<i32>; 256]; N]> {
    let mut out = [[None; 256]; N];
    let mut needed = [(1u8 << N) - 1; 256];
    for (y, states) in sections {
        if needed.iter().all(|&v| v == 0) {
            break;
        }
        let flags = states
            .palette
            .iter()
            .map(&classify)
            .collect::<Result<Vec<_>>>()?;
        let available = flags.iter().fold(0, |a, &v| a | v);
        if available == 0 {
            continue;
        }
        for (col, pending) in needed.iter_mut().enumerate() {
            if *pending & available == 0 {
                continue;
            }
            for row in (0..16).rev() {
                let mut hits = flags[states.index(row * 256 + col)?] & *pending;
                *pending &= !hits;
                while hits != 0 {
                    let map = hits.trailing_zeros() as usize;
                    out[map][col] = Some(y * 16 + row as i32);
                    hits &= hits - 1;
                }
                if *pending & available == 0 {
                    break;
                }
            }
        }
    }
    Ok(out)
}

pub(crate) fn average(data: &[u8]) -> Result<i64> {
    let root: Value = fastnbt::from_bytes(data)?;
    let Value::Compound(body) = get(&root, "Level").unwrap_or(&root) else {
        bail!("invalid chunk root")
    };
    if let Some(value) = crate::legacy::average(body)? {
        return Ok(value);
    }
    let [heights] = scan(&sections(body)?, |state| {
        let id = name(state).context("missing block ID")?;
        Ok(u8::from(!matches!(
            id,
            "minecraft:air"
                | "minecraft:cave_air"
                | "minecraft:void_air"
                | "minecraft:barrier"
                | "minecraft:structure_void"
        )))
    })?;
    Ok(i64::from(heights.into_iter().flatten().sum::<i32>()) / 256)
}

pub(crate) fn repair(tags: &mut Tags, version: i64, explicit: bool) -> Result<bool> {
    if let Some(changed) = crate::legacy::repair(tags)? {
        return Ok(changed);
    }
    let Some(column) = TABLE
        .versions
        .partition_point(|&v| v <= version)
        .checked_sub(1)
    else {
        ensure!(
            !explicit,
            "FixHeightmaps requires a flattened chunk from 18w19a or later"
        );
        return Ok(false);
    };
    let sections = sections(tags)?;
    if sections.is_empty() && !tags.contains_key("Heightmaps") {
        return Ok(false);
    }
    let min = i32::from(i8::try_from(
        tags.get("yPos")
            .and_then(Value::as_i64)
            .unwrap_or(if version >= 2834 { -4 } else { 0 }),
    )?);
    // A sparse save can omit upper air sections. Use the standard 9-bit
    // minimum for vanilla dimensions and widen for taller custom dimensions.
    let mut height = 256;
    for (y, states) in &sections {
        ensure!(*y >= min, "terrain section below dimension minimum");
        height = height.max((y - min + 1) * 16);
        for state in states.palette {
            let id = name(state).context("missing block ID")?;
            if !id.starts_with("minecraft:") {
                ensure!(!explicit, "unknown heightmap behavior for {id}");
                // The block change has already invalidated stale maps. Leave
                // regeneration to the modded game instead of assuming air.
                return Ok(false);
            }
        }
    }
    let bits = (i32::BITS - height.leading_zeros()) as usize;
    let maps = scan::<5>(&sections, |state| {
        let id = name(state).context("missing block ID")?;
        Ok(TABLE.flags.get(id).map_or(0, |v| v[column] - b'A'))
    })?;
    let mut changed = false;
    let Value::Compound(saved) = tags
        .entry("Heightmaps".into())
        .or_insert_with(|| Value::Compound(Tags::new()))
    else {
        bail!("invalid Heightmaps")
    };
    for (key, heights) in NAMES.into_iter().zip(maps) {
        if (key == "LIGHT_BLOCKING" && version >= 1901)
            || (key == "WORLD_SURFACE" && version < 1503)
        {
            continue;
        }
        let values = heights.map(|top| top.map_or(0, |y| (y + 1 - min * 16) as u16));
        let tag = Value::LongArray(pack(&values, bits, version >= 2529));
        if saved.get(key) != Some(&tag) {
            saved.insert(key.into(), tag);
            changed = true;
        }
    }
    Ok(changed)
}
