//! Compile a custom overlay once, then reuse it across background tile jobs.
use crate::{
    blocks,
    overlay::Metric,
    region::LAYERS,
    selection::{Mask, Region},
};
use anyhow::{Context, Result, bail, ensure};
use std::collections::HashSet;

#[path = "block_count.rs"]
mod block_count;

// A POI section key such as "1" is a compound field. Only "[1]"
// indexes a list or numeric array. Keep this distinction in both readers.
#[derive(Debug, PartialEq, serde::Serialize)]
#[serde(untagged)]
pub(crate) enum PathStep {
    Field(String),
    Index(usize),
}

impl PathStep {
    fn new(text: String, escaped: bool) -> Result<Self> {
        ensure!(!text.is_empty(), "empty path component");
        if !escaped
            && let Some(digits) = text.strip_prefix('[').and_then(|s| s.strip_suffix(']'))
            && !digits.is_empty()
            && digits.bytes().all(|b| b.is_ascii_digit())
        {
            // NBT stores collection lengths as signed 32-bit integers.
            let index = digits.parse::<i32>().context("invalid list index")?;
            return Ok(Self::Index(index as usize));
        }
        Ok(Self::Field(text))
    }
}

fn path_steps(path: &str) -> Result<(Vec<PathStep>, bool)> {
    let mut steps = Vec::new();
    let mut field = String::new();
    let mut escaped = false;
    let mut size = false;
    let mut chars = path.char_indices();
    while let Some((i, c)) = chars.next() {
        match c {
            '\\' => {
                let (_, literal) = chars.next().context("incomplete escape at end of path")?;
                field.push(literal);
                escaped = true;
            }
            '/' => {
                steps.push(PathStep::new(std::mem::take(&mut field), escaped)?);
                ensure!(steps.len() < 64, "path exceeds 64 steps");
                escaped = false;
            }
            '.' if &path[i..] == ".size" => {
                size = true;
                break;
            }
            _ => field.push(c),
        }
    }
    steps.push(PathStep::new(field, escaped)?);
    Ok((steps, size))
}

// The bridge needs the same field/index distinction as the native reader.
// The outer keys follow PathOverlay's JSON format.
#[derive(Debug, PartialEq, serde::Serialize)]
pub(crate) struct NbtPath {
    #[serde(rename = "root")]
    layer: String,
    #[serde(rename = "path")]
    steps: Vec<PathStep>,
    size: bool,
}

impl NbtPath {
    pub(crate) fn parse(input: &str) -> Result<Self> {
        let (layer, tail) = input
            .split_once('/')
            .context("use layer/path, for example region/sections.size")?;
        ensure!(LAYERS.contains(&layer), "expected region, entities or poi");
        let (steps, size) = path_steps(tail)?;
        Ok(Self {
            layer: layer.to_owned(),
            steps,
            size,
        })
    }
}

#[derive(Debug, PartialEq)]
pub(crate) enum Data {
    Blocks(HashSet<String>),
    Script(Box<crate::script::Program>),
    Trusted(Box<crate::groovy::Groovy>),
    Map(crate::overlay::live::Reader),
    Path(NbtPath),
}

/// A single chunk at a time, with palette scratch space shared across a region.
pub(crate) enum Sampler<'a> {
    Blocks(block_count::Counter<'a>),
    Path(&'a NbtPath),
}

impl Sampler<'_> {
    pub(crate) fn value(&mut self, bytes: &[u8], r: Region, i: usize) -> Result<i64> {
        match self {
            Self::Blocks(counter) => counter.count(bytes),
            Self::Path(path) => crate::nbt_wire::overlay_number(bytes, &path.steps, path.size)
                .with_context(|| format!("invalid NBT in {}/{} slot {i}", path.layer, r.name())),
        }
    }
}

impl Data {
    pub(crate) fn sampler(&self) -> Option<Sampler<'_>> {
        match self {
            Self::Blocks(ids) => Some(Sampler::Blocks(block_count::Counter::new(ids))),
            Self::Path(path) => Some(Sampler::Path(path)),
            _ => None,
        }
    }

    /// Keep a bounded reference to the exact compiled query. Paths already
    /// have a 64-step limit. Large lists still work without retaining them.
    pub(super) fn reusable_terrain(&self) -> bool {
        const MAX_TEXT: usize = 1024;
        match self {
            Self::Blocks(ids) => {
                ids.capacity() <= 64 && ids.iter().map(String::capacity).sum::<usize>() <= MAX_TEXT
            }
            Self::Path(path) if path.layer == "region" => {
                path.steps
                    .iter()
                    .map(|step| match step {
                        PathStep::Field(key) => key.capacity(),
                        PathStep::Index(_) => 0,
                    })
                    .sum::<usize>()
                    <= MAX_TEXT
            }
            _ => false,
        }
    }

    pub fn parse(metric: Metric, input: &str) -> Result<Self> {
        ensure!(input.len() <= 65536, "overlay data exceeds 64 KiB");
        match metric {
            Metric::Blocks => Ok(Self::Blocks(
                input.split(',').map(blocks::id).collect::<Result<_>>()?,
            )),
            Metric::Script => Ok(Self::Script(Box::new(crate::script::Program::compile(
                input,
            )?))),
            Metric::Path => Ok(Self::Path(NbtPath::parse(input)?)),
            _ => bail!("{} takes no overlay data", metric.name()),
        }
    }
    pub(crate) fn sum_layer(&self, layer: &str, explicit: bool) -> bool {
        match self {
            Self::Blocks(_) => false,
            Self::Path(path) => path.layer == layer,
            // A location-only script still runs in a sidecar-only region.
            // The script decides which files it actually needs to read.
            Self::Script(_) | Self::Trusted(_) | Self::Map(_) => explicit,
        }
    }

    pub fn read(
        &self,
        root: &crate::world::Layers,
        r: Region,
        scope: crate::overlay::Scope<'_>,
        sampled: Option<&mut Mask>,
    ) -> Result<Box<[i64; 1024]>> {
        // A selection sum counts script callbacks, including vacant positions.
        // Native scripts also need the terrain mask to avoid opening absent files.
        let include_vacant = |sampled: Option<&mut Mask>| match sampled {
            Some(bits) => {
                *bits = scope.mask(Mask::FULL);
                true
            }
            None => false,
        };
        let layer = match self {
            Self::Blocks(_) => "region",
            Self::Trusted(program) => return program.scan(root, r, scope, include_vacant(sampled)),
            Self::Map(reader) => return reader.read(root, r, scope, include_vacant(sampled)),
            Self::Script(program) => return program.overlay_layers(root, r, scope, sampled),
            Self::Path(path) => &path.layer,
        };
        let mut sampler = self.sampler().expect("block count or NBT path");
        let dir = root.dir(layer);
        let mut values = Box::new([0; 1024]);
        if !dir.join(r.name()).try_exists()? {
            return Ok(values);
        }
        let mut reader = scope.reader(dir, r)?;
        let (mut buf, mut bytes) = (Vec::new(), Vec::new());
        let records = scope.mask(reader.mask);
        if let Some(sampled) = sampled {
            *sampled = sampled.union(records);
        }
        for i in reader.scan_order(records) {
            scope.check()?;
            let (_, bytes) = reader.decode_view(i, &mut buf, &mut bytes)?;
            values[i] = sampler.value(bytes, r, i)?;
        }
        Ok(values)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tags;
    use fastnbt::{ByteArray, IntArray, LongArray, Value, nbt};

    // Independent oracle on records that can be fully decoded.
    fn value(node: &Value, steps: &[PathStep], size: bool) -> Option<i64> {
        let Some((step, rest)) = steps.split_first() else {
            return if size {
                tags::length(node).map(|n| n as i64)
            } else {
                node.as_i64()
            };
        };
        match (node, step) {
            (Value::Compound(fields), PathStep::Field(name)) => {
                value(fields.get(name)?, rest, size)
            }
            (Value::List(list), PathStep::Index(i)) => value(list.get(*i)?, rest, size),
            (_, PathStep::Index(i)) if rest.is_empty() && !size => match node {
                Value::ByteArray(a) => Some(i64::from(*a.get(*i)?)),
                Value::IntArray(a) => Some(i64::from(*a.get(*i)?)),
                Value::LongArray(a) => a.get(*i).copied(),
                _ => None,
            },
            _ => None,
        }
    }

    #[test]
    fn overlay_paths_distinguish_compound_keys_from_collection_indices() -> Result<()> {
        let mut fields = fastnbt::nbt!({
            "group":{"1":42i32, "[1]":91i32, "[key]":29i32, "[]":13i8},
            "row":[18i32,71i32],
            "items":IntArray::new(vec![22,26]),
            "label.size":9i32, "a/b":7i8
        });
        let Value::Compound(ref mut map) = fields else {
            unreachable!()
        };
        map.insert("name\\".into(), nbt!([1i32, 2i32]));
        let bytes = fastnbt::to_bytes(&fields)?;
        let decoded: Value = fastnbt::from_bytes(&bytes)?;
        for (path, expected) in [
            ("group/1", 42),
            ("group/[1]", 0),
            (r"group/\[1]", 91),
            ("group/[key]", 29),
            ("group/[]", 13),
            ("row/1", 0),
            ("row/[1]", 71),
            ("row/[01]", 71),
            (r"row/\[1]", 0),
            ("row/[2147483647]", 0),
            ("items/1", 0),
            ("items/[1]", 26),
            (r"label\.size", 9),
            (r"name\\.size", 2),
            (r"a\/b", 7),
        ] {
            let (steps, size) = path_steps(path)?;
            assert_eq!(
                value(&decoded, &steps, size).unwrap_or(0),
                expected,
                "{path}"
            );
            assert_eq!(
                crate::nbt_wire::overlay_number(&bytes, &steps, size)?,
                expected,
                "{path}"
            );
        }
        Ok(())
    }

    #[test]
    fn invalid_paths_fail_during_compilation() {
        for path in [
            "",
            ".size",
            "bad/",
            "/bad",
            "a//b",
            "x\\",
            "list/[2147483648]",
            "list/[999999999999999999999].size",
        ] {
            assert!(path_steps(path).is_err(), "{path:?}");
        }
        assert!(path_steps(&["x"; 64].join("/")).is_ok());
        assert!(path_steps(&["x"; 65].join("/")).is_err());
    }

    #[test]
    fn overlay_projection_agrees_with_full_decode_on_scalars_arrays_and_lists() -> Result<()> {
        let root = nbt!({
            "Level": {
                "Sections":[
                    {"Y":-4i8,"Palette":[{"Name":"stone"}],"words":LongArray::new(vec![0, i64::MIN])},
                    {"Y":11i8,"Palette":[],"words":LongArray::new(vec![i64::MAX])}
                ],
                "bytes":ByteArray::new(vec![-128, 0, 127]),
                "ints":IntArray::new(vec![i32::MIN, i32::MAX]),
                "nested":[[3i16,4i16],[5i16,6i16]],
                "height":-33.875f32,
                "weight":8.9f64,
                "plain":"123",
                "水💎":{"data":123i64},
                "1":42i8
            }
        });
        let input = fastnbt::to_bytes(&root)?;
        let decoded: Value = fastnbt::from_bytes(&input)?;
        for tail in [
            "",
            "/Sections",
            "/Sections/[0]/Y",
            "/Sections/[1]/words",
            "/Sections/[1]/words/[0]",
            "/Sections/[0]/words/[1]",
            "/Sections/[0]/Palette/[0]",
            "/Sections/[1]/Palette",
            "/Sections/[3]",
            "/Sections/not_a_number",
            "/Sections/[0]/Y/bad",
            "/bytes",
            "/bytes/[0]",
            "/bytes/[2]",
            "/bytes/[3]",
            "/ints/[1]",
            "/ints/[1]/[0]",
            "/nested/[1]/[1]",
            "/nested/[0]",
            "/height",
            "/weight",
            "/plain",
            "/水💎/data",
            "/1",
            "/absent",
        ] {
            let (path, _) = path_steps(&format!("Level{tail}"))?;
            for size in [false, true] {
                let expected = value(&decoded, &path, size).unwrap_or(0);
                assert_eq!(
                    crate::nbt_wire::overlay_number(&input, &path, size)?,
                    expected,
                    "{path:?}, size={size}"
                );
            }
        }
        Ok(())
    }

    #[test]
    fn skipped_siblings_count_the_whole_path_toward_the_depth_limit() -> Result<()> {
        use crate::nbt_wire::{editable, overlay_number};

        for (path, size) in [
            ("absent", false),
            ("a/a/a/absent", false),
            ("a/a", true),
            ("a/a/[0]", false),
        ] {
            let (steps, _) = path_steps(path)?;
            for depth in [256, 257] {
                // A primitive and a one-item list ending at the same depth.
                for list in [false, true] {
                    let mut bytes = b"\x0a\0\0".to_vec();
                    let containers = depth - 1 - usize::from(list);
                    for _ in 0..containers {
                        bytes.extend(b"\x0a\0\x01a");
                    }
                    if list {
                        bytes.extend(b"\x09\0\x01x\x01\0\0\0\x01\x03");
                    } else {
                        bytes.extend(b"\x01\0\x01x\x03");
                    }
                    bytes.resize(bytes.len() + containers + 1, 0);
                    let accepted = overlay_number(&bytes, &steps, size).is_ok();
                    assert_eq!(accepted, depth == 256, "{path} at {depth}, list={list}");
                    assert_eq!(accepted, editable(&bytes).is_ok());
                }
            }
        }
        Ok(())
    }

    #[test]
    fn overlay_projection_checks_skipped_data_and_keeps_last_duplicate() -> Result<()> {
        let path = [PathStep::Field("v".into())];
        let duplicate = b"\x0a\0\0\x01\0\x01v\x05\x01\0\x01v\xff\0";
        let decoded: Value = fastnbt::from_bytes(duplicate)?;
        for (steps, size) in [(&path[..], false), (&[][..], true)] {
            assert_eq!(
                crate::nbt_wire::overlay_number(duplicate, steps, size)?,
                value(&decoded, steps, size).unwrap()
            );
        }
        let input = b"\x0a\0\0\x01\0\x01v\x05\x0a\0\x01x\x08\0\x01y\0\x01z\0\0";
        assert_eq!(crate::nbt_wire::overlay_number(input, &path, false)?, 5);
        for end in 0..input.len() {
            assert!(crate::nbt_wire::overlay_number(&input[..end], &path, false).is_err());
        }
        let mut bad = input.to_vec();
        bad[input.len() - 3] = 0xff;
        assert!(crate::nbt_wire::overlay_number(&bad, &path, false).is_err());
        Ok(())
    }
}
