//! Before 21w43a, a protochunk can schedule a tick by position alone.
//! Inspect the original palette while it is still available. A tick left
//! behind would otherwise run against whichever block replaces it.
use super::{Records, States, Tags, Target, control_ticks, name, properties};
use crate::heights::Span;
use anyhow::{Result, bail, ensure};
use fastnbt::Value;
use std::sync::Arc;

pub(super) struct SectionEdits<'a> {
    pub records: &'a mut Records,
    bottom: i32,
    queues: [Option<&'a mut Value>; 2],
}

impl<'a> SectionEdits<'a> {
    pub fn split(
        tags: &'a mut Tags,
        key: &str,
        legacy: Option<Span>,
        records: &'a mut Records,
    ) -> Result<Option<(&'a mut Vec<Value>, Self)>> {
        let (sections, bottom, queues) = match legacy {
            Some(span) if (1466..2841).contains(&span.version) => {
                // The queue itself may be shorter than the dimension. Its
                // length cannot determine which section owns a position.
                if span.version >= 2694 && span.layers.is_none() && !tags.contains_key("yPos") {
                    for key in ["ToBeTicked", "LiquidsToBeTicked"] {
                        if let Some(queue) = tags.get(key) {
                            ensure!(
                                matches!(queue, Value::List(rows) if rows.iter().all(|row|
                                    matches!(row, Value::List(items) if items.is_empty()))),
                                "cannot locate {key} without a saved section origin"
                            );
                        }
                    }
                }
                let [sections, blocks, fluids] =
                    tags.get_disjoint_mut([key, "ToBeTicked", "LiquidsToBeTicked"]);
                (sections, span.min, [blocks, fluids])
            }
            _ => (tags.get_mut(key), 0, [None, None]),
        };
        match sections {
            None => Ok(None),
            Some(Value::List(list)) => Ok(Some((
                list,
                Self {
                    records,
                    bottom,
                    queues,
                },
            ))),
            _ => bail!("invalid section list"),
        }
    }

    pub fn filter_ticks(
        &mut self,
        y: i32,
        states: &States<'_>,
        rules: &[Option<(&Arc<Target>, bool)>],
    ) -> Result<()> {
        let Ok(row) = usize::try_from(y - self.bottom) else {
            return Ok(());
        };
        for (key, queue) in ["ToBeTicked", "LiquidsToBeTicked"]
            .into_iter()
            .zip(&mut self.queues)
        {
            let Some(queue) = queue else { continue };
            let Value::List(rows) = queue else {
                bail!("invalid {key}")
            };
            ensure!(rows.len() <= 256, "too many {key} rows");
            let Some(entry) = rows.get_mut(row) else {
                continue;
            };
            let Value::List(ticks) = entry else {
                bail!("invalid {key} row {row}")
            };
            if ticks.is_empty() {
                continue;
            }
            // Compact in place, preserving order and duplicate updates.
            let mut kept = 0;
            for i in 0..ticks.len() {
                let Value::Short(pos) = ticks[i] else {
                    bail!("invalid {key} entry in row {row}")
                };
                ensure!(
                    (0..4096).contains(&pos),
                    "invalid {key} position {pos} in row {row}"
                );
                // Packed ticks are ZYX. Block states are YZX.
                let pos = pos as usize;
                let slot = (pos & 15) | ((pos & 0xf0) << 4) | ((pos & 0xf00) >> 4);
                let old = states.index(slot)?;
                if let Some((target, _)) = rules[old]
                    && !target.settings_only()
                {
                    let state = &states.palette[old];
                    let props = properties(state);
                    let keep = if key == "ToBeTicked" {
                        name(state)
                            .is_some_and(|id| control_ticks::keep_named_update(id, props, target))
                    } else {
                        control_ticks::waterlogged(props) && control_ticks::carries_water(target)
                    };
                    if !keep {
                        continue;
                    }
                }
                if i != kept {
                    ticks.swap(i, kept);
                }
                kept += 1;
            }
            ticks.truncate(kept);
            if kept == 0 {
                self.records.clear_row(key, rows.len(), row)?;
            }
        }
        Ok(())
    }
}
