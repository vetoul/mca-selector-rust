//! Reference arrays describe a structure's footprint. Starts describe the
//! individual points to mark on the map. Decode only the requested subtree.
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

pub(crate) fn canonical(name: &str) -> String {
    let name = name.strip_prefix("minecraft:").unwrap_or(name);
    if name.contains(':') {
        name.into()
    } else {
        name.to_ascii_lowercase()
    }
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

#[derive(Deserialize)]
struct RawPoints {
    #[serde(alias = "Starts")]
    starts: Option<BTreeMap<String, fastnbt::Value>>,
}
pub(crate) fn raw_starts(data: &[u8]) -> Result<BTreeMap<String, fastnbt::Value>> {
    let root: Root<RawPoints> = fastnbt::from_bytes(data)?;
    Ok(root
        .level
        .and_then(|b| b.structures)
        .or(root.structures)
        .and_then(|t| t.starts)
        .unwrap_or_default())
}

pub type Markers = BTreeMap<usize, Vec<String>>;

pub fn read(root: &Path, region: Region) -> Result<Markers> {
    let mut file = Reader::open(&root.join("region"), region)?;
    let mut markers = Markers::new();
    let (mut buf, mut data) = (Vec::new(), Vec::new());
    let mut count = 0;
    for i in file.mask.indices() {
        let (_, bytes) = file.decode_view(i, &mut buf, &mut data)?;
        let ids = starts(bytes).with_context(|| format!("invalid structure starts in slot {i}"))?;
        if !ids.is_empty() {
            count += ids.len();
            ensure!(count <= 8192, "too many markers in one region");
            markers.insert(i, ids);
        }
    }
    Ok(markers)
}
