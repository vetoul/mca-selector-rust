//! Numeric note blocks store both settings in the block entity. They have no
//! placement bits to change, and retuning one must not invalidate terrain.
use super::{Affected, Point, Tags};
use anyhow::{Context, Result, bail, ensure};
use fastnbt::Value;

#[derive(Clone, Copy)]
pub(super) struct Patch {
    note: Option<i8>,
    powered: Option<i8>,
    palette_only: bool,
}

impl Patch {
    pub(super) fn parse(from: &str, to: &str, props: Option<&Value>) -> Result<Option<Self>> {
        let Some(Value::Compound(edits)) = props else {
            return Ok(None);
        };
        let note_block = |id: &str| matches!(id, "minecraft:note_block" | "minecraft:noteblock");
        if edits.is_empty() || !note_block(from) || !note_block(to) {
            return Ok(None);
        }
        let mut patch = Self {
            note: None,
            powered: None,
            palette_only: false,
        };
        for (key, value) in edits {
            let text = value
                .as_str()
                .context("expected a note block property string")?;
            match key.as_str() {
                "note" => {
                    let pitch = text
                        .parse::<i8>()
                        .ok()
                        .filter(|n| (0..=24).contains(n) && n.to_string() == text)
                        .context("note block pitch must be 0 to 24")?;
                    patch.note = Some(pitch);
                }
                "powered" => {
                    patch.powered = Some(match text {
                        "true" => 1,
                        "false" => 0,
                        _ => bail!("note block powered must be true or false"),
                    })
                }
                // The supporting block determines the instrument before 1.13.
                "instrument" if !text.is_empty() => patch.palette_only = true,
                _ => bail!("invalid note block property {key}"),
            }
        }
        Ok(Some(patch))
    }

    pub(super) fn numeric(self) -> bool {
        !self.palette_only
    }

    fn fields(self) -> impl Iterator<Item = (&'static str, i8)> {
        [("note", self.note), ("powered", self.powered)]
            .into_iter()
            .filter_map(|(key, value)| value.map(|v| (key, v)))
    }

    // Validate every selected record before changing the first one. A mask
    // per section detects duplicates regardless of the order of TileEntities.
    pub(super) fn apply(self, body: &mut Tags, chunk: Point, positions: &Affected) -> Result<bool> {
        let Some(Value::List(records)) = body.get_mut("TileEntities") else {
            bail!("missing note block entities")
        };
        let mut seen = Affected::default();
        let mut changes = Vec::new();
        for (index, record) in records.iter().enumerate() {
            let Value::Compound(tags) = record else {
                continue;
            };
            let coord = |key: &str| i32::try_from(tags.get(key)?.as_i64()?).ok();
            let (Some(x), Some(y), Some(z)) = (coord("x"), coord("y"), coord("z")) else {
                continue;
            };
            if !positions.hit(chunk, x, y, z) {
                continue;
            }
            ensure!(
                matches!(
                    tags.get("id").and_then(Value::as_str),
                    Some("Music" | "minecraft:noteblock" | "noteblock")
                ),
                "unexpected note block entity at {x}, {y}, {z}"
            );
            let i = ((y & 15) * 256 + (z & 15) * 16 + (x & 15)) as usize;
            ensure!(
                seen.mark(y >> 4, i),
                "duplicate note block entity at {x}, {y}, {z}"
            );
            let mut changed = false;
            for (key, next) in self.fields() {
                let Some(Value::Byte(value)) = tags.get(key) else {
                    bail!("missing or invalid note block {key} at {x}, {y}, {z}")
                };
                changed |= *value != next;
            }
            if changed {
                changes.push(index);
            }
        }
        ensure!(seen.0 == positions.0, "missing note block entity");
        for &index in &changes {
            let Value::Compound(tags) = &mut records[index] else {
                unreachable!()
            };
            for (key, value) in self.fields() {
                *tags.get_mut(key).expect("validated note block field") = Value::Byte(value);
            }
        }
        Ok(!changes.is_empty())
    }
}
