//! Pending vanilla chunk upgrades use two different coordinate systems.
//! Tick positions are absolute blocks (possibly across a chunk boundary).
//! Indices keys count sections from the floor and values are local positions.
use super::{Role, Sections, Tags, index};
use crate::nbt_wire::{Records, SectionEdits};
use anyhow::{Context, Result, bail, ensure};
use fastnbt::Value;
use std::ops::Range;

const TICKS: [&str; 2] = ["neighbor_block_ticks", "neighbor_fluid_ticks"];

fn fields(t: &mut Tags) -> Result<Option<&mut Tags>> {
    match t.get_mut("UpgradeData") {
        None => Ok(None),
        Some(Value::Compound(fields)) => Ok(Some(fields)),
        Some(_) => bail!("invalid UpgradeData"),
    }
}

pub(crate) fn translate(t: &mut Tags, (dx, dz): (i32, i32), dy: i32) -> Result<()> {
    let Some(data) = fields(t)? else {
        return Ok(());
    };
    for name in TICKS {
        let Some(list) = data.get_mut(name) else {
            continue;
        };
        let Value::List(ticks) = list else {
            bail!("invalid {name}")
        };
        for entry in ticks {
            let Value::Compound(tick) = entry else {
                bail!("invalid {name} entry")
            };
            for (axis, delta) in [("x", dx), ("y", dy), ("z", dz)] {
                let Some(Value::Int(n)) = tick.get_mut(axis) else {
                    bail!("invalid {name} coordinate {axis}")
                };
                *n = n
                    .checked_add(delta)
                    .context("upgrade tick coordinate overflow")?;
            }
        }
    }
    Ok(())
}

fn row_y(key: &str, bottom: i32) -> Result<i32> {
    let row: u8 = key.parse().context("invalid upgrade section index")?;
    ensure!(row.to_string() == key, "invalid upgrade section index");
    bottom
        .checked_add(i32::from(row))
        .context("upgrade section height overflow")
}

fn check_range(y: i32, build: Option<&Range<i32>>) -> Result<()> {
    ensure!(
        build.is_none_or(|range| range.contains(&y)),
        "upgrade data outside saved build range"
    );
    Ok(())
}

impl Sections {
    pub(super) fn retain_upgrades(
        &self,
        t: &mut Tags,
        role: Role,
        bottom: i32,
        build: Option<&Range<i32>>,
        records: &mut Records,
    ) -> Result<bool> {
        let Some(data) = fields(t)? else {
            return Ok(false);
        };
        let shift = if role == Role::Source { self.shift } else { 0 };
        let mut changed = false;
        for name in TICKS {
            let Some(list) = data.get_mut(name) else {
                continue;
            };
            let Value::List(ticks) = list else {
                bail!("invalid {name}")
            };
            let moves = records.upgrade_ticks.entry(name).or_default();
            moves.reserve(ticks.len());
            for tick in std::mem::take(ticks) {
                let y = index(&tick, name)?;
                if self.included(y, role) {
                    check_range(y + shift, build)?;
                    moves.push(Some(ticks.len() as u32));
                    ticks.push(tick);
                } else {
                    changed = true;
                    moves.push(None);
                }
            }
        }
        if let Some(indices) = data.get_mut("Indices") {
            let Value::Compound(rows) = indices else {
                bail!("invalid upgrade indices")
            };
            for (key, row) in std::mem::take(rows) {
                ensure!(
                    matches!(row, Value::IntArray(_)),
                    "invalid upgrade index row"
                );
                let y = row_y(&key, bottom)?;
                if self.included(y, role) {
                    let to = y
                        .checked_add(shift)
                        .context("upgrade section height overflow")?;
                    check_range(to, build)?;
                    let key =
                        u8::try_from(to - bottom).context("upgrade section outside dimension")?;
                    rows.insert(key.to_string(), row);
                } else {
                    changed = true;
                }
            }
        }
        Ok(changed)
    }
}

pub(super) fn merge(
    s: &mut Tags,
    d: &mut Tags,
    bottom: i32,
    build: Option<&Range<i32>>,
    edits: &mut SectionEdits,
) -> Result<()> {
    let Some(source) = fields(s)? else {
        return Ok(());
    };
    let has_work = TICKS
        .iter()
        .any(|name| matches!(source.get(*name), Some(Value::List(items)) if !items.is_empty()))
        || matches!(source.get("Indices"), Some(Value::Compound(rows)) if !rows.is_empty())
        || matches!(source.get("Sides"), Some(Value::Byte(mask)) if *mask != 0);
    if !has_work {
        return Ok(());
    }
    let Value::Compound(dest) = d
        .entry("UpgradeData".into())
        .or_insert_with(|| Value::Compound(Tags::new()))
    else {
        bail!("invalid destination UpgradeData")
    };
    // The side flags describe whole chunk edges. Keep pending work on both
    // sides of the splice without importing unrelated extension tags.
    if let Some(sides) = source.get("Sides") {
        let Value::Byte(mask) = sides else {
            bail!("invalid upgrade sides")
        };
        let Value::Byte(active) = dest.entry("Sides".into()).or_insert(Value::Byte(0)) else {
            bail!("invalid destination upgrade sides")
        };
        *active |= *mask;
    }
    if let Some(Value::Compound(rows)) = source.remove("Indices")
        && !rows.is_empty()
    {
        let Value::Compound(target) = dest
            .entry("Indices".into())
            .or_insert_with(|| Value::Compound(Tags::new()))
        else {
            bail!("invalid destination upgrade indices")
        };
        for (key, row) in rows {
            check_range(row_y(&key, bottom)?, build)?;
            ensure!(
                target.insert(key, row).is_none(),
                "overlapping upgrade indices"
            );
        }
    }
    for name in TICKS {
        let Some(Value::List(entries)) = source.remove(name) else {
            continue;
        };
        if entries.is_empty() {
            continue;
        }
        for tick in &entries {
            check_range(index(tick, name)?, build)?;
        }
        let Value::List(target) = dest
            .entry(name.into())
            .or_insert_with(|| Value::List(vec![]))
        else {
            bail!("invalid destination {name}")
        };
        if let Some(moves) = edits.source.upgrade_ticks.get_mut(name) {
            for position in moves.iter_mut().flatten() {
                *position += target.len() as u32;
            }
        }
        target.extend(entries);
    }
    Ok(())
}
