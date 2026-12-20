//! Compile a custom overlay once, then reuse it across background tile jobs.
use crate::{
    blocks,
    overlay::Metric,
    query::get,
    region::{LAYERS, Reader},
    selection::Region,
    tags,
};
use anyhow::{Context, Result, bail, ensure};
use fastnbt::Value;
use std::collections::HashSet;

#[derive(Debug, PartialEq)]
pub(crate) enum Data {
    Blocks(HashSet<String>),
    Script(Box<crate::script::Program>),
    Trusted(Box<crate::groovy::Groovy>),
    Path {
        layer: String,
        steps: Vec<String>,
        size: bool,
    },
}

impl Data {
    pub fn parse(metric: Metric, input: &str) -> Result<Self> {
        ensure!(input.len() <= 65536, "overlay data exceeds 64 KiB");
        match metric {
            Metric::Blocks => Ok(Self::Blocks(
                input.split(',').map(blocks::id).collect::<Result<_>>()?,
            )),
            Metric::Script => Ok(Self::Script(Box::new(crate::script::Program::compile(
                input,
            )?))),
            Metric::Path => {
                let (layer, tail) = input
                    .split_once('/')
                    .context("use layer/path, for example region/sections.size")?;
                ensure!(LAYERS.contains(&layer), "expected region, entities or poi");
                let size = tail.ends_with(".size") && !tail.ends_with(r"\.size");
                let tail = if size { &tail[..tail.len() - 5] } else { tail };
                let mut steps = vec![];
                let mut step = String::new();
                let mut escaped = false;
                for c in tail.chars() {
                    if escaped {
                        step.push(c);
                        escaped = false;
                    } else if c == '\\' {
                        escaped = true;
                    } else if c == '/' {
                        steps.push(std::mem::take(&mut step));
                    } else {
                        step.push(c);
                    }
                }
                ensure!(!escaped, "incomplete escape at end of path");
                steps.push(step);
                ensure!(steps.len() <= 64, "path exceeds 64 steps");
                for k in &mut steps {
                    ensure!(!k.is_empty(), "empty path component");
                    if k.starts_with('[') {
                        *k = k[1..]
                            .strip_suffix(']')
                            .context("expected [index]")?
                            .parse::<usize>()
                            .context("invalid list index")?
                            .to_string();
                    }
                }
                Ok(Self::Path {
                    layer: layer.to_owned(),
                    steps,
                    size,
                })
            }
            _ => bail!("{} takes no overlay data", metric.name()),
        }
    }
    pub fn read(
        &self,
        root: &crate::world::Layers,
        r: Region,
        scope: crate::overlay::Scope<'_>,
    ) -> Result<Box<[i64; 1024]>> {
        let layer = match self {
            Self::Blocks(_) => "region",
            Self::Trusted(program) => return program.scan(root, r, scope, false),
            Self::Script(program) => return program.overlay_layers(root, r, scope),
            Self::Path { layer, .. } => layer,
        };
        let dir = root.dir(layer);
        let mut values = Box::new([0; 1024]);
        if !dir.join(r.name()).try_exists()? {
            return Ok(values);
        }
        let mut reader = Reader::open(dir, r)?;
        let (mut buf, mut bytes) = (Vec::new(), Vec::new());
        for i in reader.scan_order(scope.mask(reader.mask)) {
            scope.check()?;
            let (_, bytes) = reader.decode_view(i, &mut buf, &mut bytes)?;
            let root: Value = fastnbt::from_bytes(bytes)?;
            values[i] = match self {
                Self::Blocks(ids) => count(&root, ids)?,
                Self::Script(_) | Self::Trusted(_) => unreachable!(),
                Self::Path { steps, size, .. } => value(&root, steps, *size).unwrap_or(0),
            };
        }
        Ok(values)
    }
}

fn value(node: &Value, steps: &[String], size: bool) -> Option<i64> {
    if let Some((key, rest)) = steps.split_first() {
        value(tags::child(node, key).ok()?.as_ref(), rest, size)
    } else if size {
        tags::length(node).map(|n| n as i64)
    } else {
        node.as_i64().or_else(|| node.as_f64().map(|x| x as i64))
    }
}

fn count(root: &Value, ids: &HashSet<String>) -> Result<i64> {
    let body = get(root, "Level").unwrap_or(root);
    let mut count = 0;
    let mut numeric = None;
    let Some(Value::List(sections)) = get(body, "sections").or_else(|| get(body, "Sections"))
    else {
        return Ok(0);
    };
    for section in sections {
        let Value::Compound(t) = section else {
            bail!("invalid section")
        };
        if let Some(data) = crate::legacy::Section::read(t)? {
            let selected = numeric.get_or_insert_with(|| {
                let mut flags = [false; 4096];
                for key in ids.iter().flat_map(|s| crate::legacy::variants(s)) {
                    flags[*key as usize] = true;
                }
                flags
            });
            count += (0..4096)
                .filter(|&i| selected.get(data.state(i) as usize) == Some(&true))
                .count() as i64;
            continue;
        }
        let Some(states) = blocks::States::read(t)? else {
            continue;
        };
        let hits = states
            .palette
            .iter()
            .map(|state| blocks::name(state).is_some_and(|n| ids.contains(n)))
            .collect::<Vec<_>>();
        if hits.iter().all(|&v| v) {
            count += 4096;
        } else if hits.iter().any(|&v| v) {
            for i in 0..4096 {
                count += i64::from(hits[states.index(i)?]);
            }
        }
    }
    Ok(count)
}
