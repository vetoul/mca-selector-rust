//! Reference arrays describe a structure's footprint. Starts describe the
//! individual points to mark on the map. Decode only the requested subtree.
#[path = "structure_registry.rs"]
mod registry;
pub use registry::HiddenGroups;
pub(crate) use registry::{canonical_id, known_structure};
#[path = "structure_selection.rs"]
mod selection;
pub use selection::{Coverage, StructureRule, include_connected};

use crate::{region::Reader, selection::Region};
use anyhow::{Context, Result, ensure};
use fastnbt::LongArray;
use serde::Deserialize;
use std::{
    collections::{BTreeMap, HashSet},
    path::Path,
};

#[derive(Deserialize)]
struct Root<T> {
    #[serde(rename = "Level")]
    level: Option<Body<T>>,
    #[serde(alias = "Structures")]
    structures: Option<T>,
}
#[derive(Deserialize)]
struct Body<T> {
    #[serde(alias = "Structures")]
    structures: Option<T>,
}
#[derive(Deserialize)]
struct Footprints {
    #[serde(rename = "References", alias = "references")]
    references: Option<BTreeMap<String, LongArray>>,
}
#[derive(Deserialize)]
struct Points {
    #[serde(alias = "Starts")]
    starts: Option<BTreeMap<String, Start>>,
}
#[derive(Deserialize)]
struct Start {
    id: Option<String>,
}

pub(crate) fn box_coordinates(bb: &[i32]) -> Result<[i32; 6]> {
    let data: [i32; 6] = bb
        .try_into()
        .context("invalid structure bounding box length")?;
    ensure!(
        (0..3).all(|i| data[i] <= data[i + 3]),
        "reversed structure bounding box"
    );
    Ok(data)
}

pub(crate) fn packed((x, z): (i32, i32)) -> i64 {
    (i64::from(z) << 32) | i64::from(x as u32)
}

/// Match the legacy command-line repair. This is the chunk-local distance
/// heuristic, independent of the start graph used for partial transfers.
pub(crate) fn repair_references(
    body: &mut std::collections::HashMap<String, fastnbt::Value>,
) -> bool {
    use fastnbt::Value;
    let (Some(Value::Int(x)), Some(Value::Int(z))) = (body.get("xPos"), body.get("zPos")) else {
        return false;
    };
    let (x, z) = (*x, *z);
    let here = packed((x, z));
    let mut changed = false;
    for name in ["structures", "Structures"] {
        let Some(Value::Compound(tags)) = body.get_mut(name) else {
            continue;
        };
        for key in ["References", "references"] {
            let Some(Value::Compound(refs)) = tags.get_mut(key) else {
                continue;
            };
            for value in refs.values_mut() {
                let Value::LongArray(ids) = value else {
                    continue;
                };
                for id in ids.iter_mut() {
                    let (a, b) = (*id as i32, (*id >> 32) as i32);
                    if x.abs_diff(a) > 8 || z.abs_diff(b) > 8 {
                        *id = here;
                        changed = true;
                    }
                }
            }
        }
    }
    changed
}

pub(crate) fn canonical(name: &str) -> String {
    canonical_id(name).to_owned()
}

pub(crate) fn parse_name(name: &str) -> Result<String> {
    let name = name.trim();
    let name = if name.starts_with('\'') || name.ends_with('\'') {
        name.strip_prefix('\'')
            .and_then(|s| s.strip_suffix('\''))
            .context("unmatched quote in structure name")?
    } else {
        name
    };
    ensure!(!name.is_empty(), "missing structure name");
    Ok(canonical(name))
}

pub(crate) fn references(data: &[u8]) -> Result<HashSet<String>> {
    let root: Root<Footprints> = fastnbt::from_bytes(data)?;
    let fields = root.level.and_then(|b| b.structures).or(root.structures);
    Ok(fields
        .and_then(|s| s.references)
        .unwrap_or_default()
        .into_iter()
        .filter(|(_, refs)| !refs.is_empty())
        .map(|(name, _)| canonical(&name))
        .collect())
}

fn active_start(id: Option<&str>) -> bool {
    id.is_some_and(|id| !id.is_empty() && id != "INVALID")
}

/// References identify the entry key. Several variants can share the same id.
pub(crate) fn start_keys(data: &[u8]) -> Result<HashSet<String>> {
    let root: Root<Points> = fastnbt::from_bytes(data)?;
    Ok(root
        .level
        .and_then(|b| b.structures)
        .or(root.structures)
        .and_then(|s| s.starts)
        .unwrap_or_default()
        .into_iter()
        .filter(|(_, start)| active_start(start.id.as_deref()))
        .map(|(key, _)| canonical(&key))
        .collect())
}

pub(crate) fn starts(data: &[u8]) -> Result<Vec<String>> {
    let root: Root<Points> = fastnbt::from_bytes(data)?;
    let legacy = root.level.is_some();
    let fields = root.level.and_then(|b| b.structures).or(root.structures);
    let mut ids = Vec::new();
    for (key, start) in fields.and_then(|s| s.starts).unwrap_or_default() {
        if start.id.as_deref() == Some("INVALID") {
            continue;
        }
        // Old generators store the real ID inside the tag, whereas newer
        // versions identify variants (e.g. village_plains) by the map key.
        let name = if legacy {
            let Some(id) = start.id else { continue };
            id
        } else {
            key
        };
        ensure!(
            !name.is_empty() && name.len() <= 256 && !name.contains(char::is_control),
            "invalid structure identifier"
        );
        ids.push(canonical(&name));
    }
    ids.sort_unstable();
    ids.dedup();
    Ok(ids)
}

pub type Markers = BTreeMap<usize, Vec<String>>;

pub fn read(root: &Path, region: Region) -> Result<Markers> {
    read_layer(&root.join("region"), region)
}

pub fn read_layer(dir: &Path, region: Region) -> Result<Markers> {
    Ok(read_markers(dir, region, true, false)?
        .starts
        .unwrap_or_default())
}

#[derive(Debug, PartialEq, Eq)]
pub struct Banner {
    pub x: i32,
    pub y: i32,
    pub z: i32,
    pub name: String,
}

/// None means the layer has never been requested. An empty map is a
/// completed scan, including for regions without a single block entity.
#[derive(Default)]
pub struct MapMarkers {
    pub starts: Option<Markers>,
    pub banners: Option<BTreeMap<usize, Vec<Banner>>>,
}

/// Share the region file, decompression pass and scratch storage if the
/// user enables both layers. Names never enter the structure start index.
pub fn read_markers(
    dir: &Path,
    region: Region,
    structures: bool,
    banners: bool,
) -> Result<MapMarkers> {
    let mut file = Reader::open(dir, region)?;
    let mut markers = MapMarkers {
        starts: structures.then(Markers::new),
        banners: banners.then(BTreeMap::new),
    };
    let (mut buf, mut data) = (Vec::new(), Vec::new());
    let mut count = 0;
    let mut remaining = 2048;
    for i in file.scan_order(file.mask) {
        let (_, bytes) = file.decode_view(i, &mut buf, &mut data)?;
        if let Some(layer) = &mut markers.starts {
            let ids =
                starts(bytes).with_context(|| format!("invalid structure starts in slot {i}"))?;
            if !ids.is_empty() {
                count += ids.len();
                ensure!(count <= 8192, "too many markers in one region");
                layer.insert(i, ids);
            }
        }
        if let Some(layer) = &mut markers.banners {
            let names = crate::nbt_wire::banners(bytes, region.chunk(i), remaining)
                .with_context(|| format!("invalid banner data in slot {i}"))?;
            if !names.is_empty() {
                remaining -= names.len();
                layer.insert(i, names);
            }
        }
    }
    Ok(markers)
}
