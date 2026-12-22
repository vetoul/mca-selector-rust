//! Compile a custom overlay once, then reuse it across background tile jobs.
use crate::{blocks, overlay::Metric, region::LAYERS, selection::Region, tags};
use anyhow::{Context, Result, bail, ensure};
use fastnbt::Value;
use std::collections::HashSet;

#[path = "block_count.rs"]
mod block_count;

#[derive(Debug, PartialEq)]
pub(crate) enum Data {
    Blocks(HashSet<String>),
    Script(Box<crate::script::Program>),
    Trusted(Box<crate::groovy::Groovy>),
    Map(crate::overlay::live::Reader),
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
        let (layer, mut counter) = match self {
            Self::Blocks(ids) => ("region", Some(block_count::Counter::new(ids))),
            Self::Trusted(program) => return program.scan(root, r, scope, false),
            Self::Map(reader) => return reader.read(root, r, scope),
            Self::Script(program) => return program.overlay_layers(root, r, scope),
            Self::Path { layer, .. } => (layer.as_str(), None),
        };
        let dir = root.dir(layer);
        let mut values = Box::new([0; 1024]);
        if !dir.join(r.name()).try_exists()? {
            return Ok(values);
        }
        let mut reader = scope.reader(dir, r)?;
        let (mut buf, mut bytes) = (Vec::new(), Vec::new());
        for i in reader.scan_order(scope.mask(reader.mask)) {
            scope.check()?;
            let (_, bytes) = reader.decode_view(i, &mut buf, &mut bytes)?;
            values[i] = match (self, &mut counter) {
                (_, Some(counter)) => counter.count(bytes)?,
                (Self::Path { steps, size, .. }, None) => {
                    value(&fastnbt::from_bytes(bytes)?, steps, *size).unwrap_or(0)
                }
                _ => unreachable!(),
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
