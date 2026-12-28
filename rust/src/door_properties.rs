//! Partial door edits address both halves. Numeric chunks store each property
//! in only one of them, while named palettes repeat the properties on both.
use super::{Replacements, States, Target, Tiles, name, properties};
use crate::{legacy::Section, query::get};
use anyhow::{Context, Result, bail, ensure};
use fastnbt::Value;

#[derive(Clone, Copy, Default)]
pub(super) struct Patch {
    // Each entry holds the replacement mask and bits for one half.
    halves: [(u16, u16); 2],
}

impl Patch {
    pub(super) fn parse(from: &str, to: &str, props: Option<&Value>) -> Result<Option<Self>> {
        let Some(Value::Compound(props)) = props else {
            return Ok(None);
        };
        let door = |id: &str| {
            id == "minecraft:wooden_door"
                || (id.starts_with("minecraft:")
                    && id.ends_with("_door")
                    && crate::heights::known_block(id))
        };
        // Supplying an explicit half requests a literal state. Never infer
        // paired placement for a modded door or a single-block source.
        if props.is_empty() || props.contains_key("half") || !door(from) || !door(to) {
            return Ok(None);
        }
        let mut patch = Self::default();
        for (key, value) in props {
            let (half, shift, choices): (_, _, &[&str]) = match key.as_str() {
                "facing" => (0, 0, &["east", "south", "west", "north"]),
                "open" => (0, 2, &["false", "true"]),
                "hinge" => (1, 0, &["left", "right"]),
                "powered" => (1, 1, &["false", "true"]),
                _ => bail!("unknown door property {key}"),
            };
            let index = choices
                .iter()
                .position(|&s| Some(s) == value.as_str())
                .with_context(|| {
                    format!("invalid door {key}, expected {}", choices.join(" or "))
                })?;
            let (mask, bits) = &mut patch.halves[half];
            *mask |= (choices.len() as u16 - 1) << shift;
            *bits |= (index as u16) << shift;
        }
        Ok(Some(patch))
    }

    pub(super) fn apply(self, base: u16) -> Option<u16> {
        let (mask, bits) = self.halves[usize::from(base & 8 != 0)];
        (base & 15 < 12).then_some((base & !mask) | bits)
    }
}

impl Replacements {
    // Check the original sections in height order without changing their NBT
    // order. Only one pending lower half per column is needed. Each source
    // rule owns a distinct target, even if two rules share a destination.
    pub(super) fn validate_doors<'a>(&'a self, sections: &[Value], tiles: &Tiles) -> Result<()> {
        let mut ordered = Vec::with_capacity(sections.len());
        for section in sections {
            let Value::Compound(tags) = section else {
                bail!("invalid terrain section")
            };
            if tags.contains_key("Blocks")
                || tags.contains_key("Palette")
                || tags.contains_key("block_states")
            {
                let y = get(section, "Y")
                    .and_then(Value::as_i64)
                    .context("missing section Y")?;
                ordered.push((i8::try_from(y)?, tags));
            }
        }
        ordered.sort_unstable_by_key(|&(y, _)| y);
        let mut lower: [Option<(i32, &Target)>; 256] = [None; 256];
        for (section, tags) in ordered {
            let mut check = |i: usize, rule: &'a Target, upper: bool| -> Result<()> {
                let y = i32::from(section) * 16 + (i / 256) as i32;
                let pending = &mut lower[i % 256];
                if upper {
                    ensure!(
                        pending.take().is_some_and(
                            |(bottom, source)| bottom + 1 == y && std::ptr::eq(source, rule)
                        ),
                        "door at Y {y} has no matching lower half"
                    );
                } else {
                    ensure!(
                        pending.replace((y, rule)).is_none(),
                        "missing upper door half before Y {y}"
                    );
                }
                Ok(())
            };
            if let Some(blocks) = Section::read(tags)? {
                let rules = self.numeric_rules()?;
                if !rules.may_match(blocks.blocks, tiles) {
                    continue;
                }
                for i in 0..4096 {
                    let state = blocks.state(i);
                    if let Some(Some(rule)) = rules.states.get(usize::from(state))
                        && rule.target.edit.door().is_some()
                    {
                        check(i, &rule.target, state & 8 != 0)?;
                    }
                }
            } else if let Some(states) = States::read(tags)? {
                let rules: Vec<_> = states
                    .palette
                    .iter()
                    .map(|entry| {
                        let target = self.named.get(name(entry)?)?;
                        target.edit.door()?;
                        Some((
                            target,
                            properties(entry)
                                .and_then(|p| get(p, "half"))
                                .and_then(Value::as_str),
                        ))
                    })
                    .collect();
                if rules.iter().all(Option::is_none) {
                    continue;
                }
                let mut indices = [0; 4096];
                states.unpack(&mut indices)?;
                for (i, index) in indices.into_iter().enumerate() {
                    if let Some((rule, half)) = rules[usize::from(index)] {
                        let upper = match half {
                            Some("upper") => true,
                            Some("lower") => false,
                            _ => bail!("missing or invalid door half"),
                        };
                        check(i, rule, upper)?;
                    }
                }
            }
        }
        if let Some((y, _)) = lower.into_iter().flatten().next() {
            bail!("door at Y {y} has no matching upper half");
        }
        Ok(())
    }
}
