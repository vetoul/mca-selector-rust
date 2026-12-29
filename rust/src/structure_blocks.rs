//! A structure block stores its mode twice. Change only the requested
//! property and its matching block entity, leaving the saved template alone.
use super::{Affected, Point, Tags};
use anyhow::{Context, Result, bail, ensure};
use fastnbt::Value;

// Indexed by the 1.12 metadata nibble, in registry order.
const MODES: [(&str, &str); 4] = [
    ("save", "SAVE"),
    ("load", "LOAD"),
    ("corner", "CORNER"),
    ("data", "DATA"),
];

#[derive(Clone, Copy)]
pub(super) struct Mode(u16);

impl Mode {
    pub(super) fn numeric(self) -> u16 {
        255 * 16 + self.0
    }

    pub(super) fn matches(self, tags: &Tags) -> Result<bool> {
        Ok(tags.get("mode").and_then(Value::as_str) == Some(self.for_record(tags)?))
    }

    pub(super) fn parse(props: &Tags) -> Result<Self> {
        ensure!(props.len() == 1, "expected only structure block mode");
        let value = props.get("mode").and_then(Value::as_str);
        let index = MODES
            .iter()
            .position(|&(name, _)| Some(name) == value)
            .context("structure block mode must be save, load, corner or data")?;
        Ok(Self(index as u16))
    }

    fn for_record(self, tags: &Tags) -> Result<&'static str> {
        ensure!(
            matches!(
                tags.get("id").and_then(Value::as_str),
                Some("Structure" | "structure_block" | "minecraft:structure_block")
            ),
            "unexpected structure block entity"
        );
        let old = tags
            .get("mode")
            .and_then(Value::as_str)
            .context("missing structure block mode")?;
        let (lower, upper) = MODES[self.0 as usize];
        if MODES.iter().any(|&(_, name)| name == old) {
            Ok(upper)
        } else if MODES.iter().any(|&(name, _)| name == old) {
            Ok(lower)
        } else {
            bail!("unknown structure block mode {old}")
        }
    }
}

#[derive(Default)]
pub(super) struct Patch {
    mode: Option<Mode>,
    positions: Affected,
}

impl Patch {
    pub(super) fn mark(&mut self, mode: Mode, y: i32, i: usize) -> Result<()> {
        // Overlapping replacement rules are rejected during resolution.
        self.mode = Some(mode);
        ensure!(
            self.positions.mark(y, i),
            "duplicate structure block position"
        );
        Ok(())
    }

    pub(super) fn apply(&self, body: &mut Tags, chunk: Point, legacy: bool) -> Result<bool> {
        let Some(mode) = self.mode else {
            return Ok(false);
        };
        let key = if legacy {
            "TileEntities"
        } else {
            "block_entities"
        };
        let Some(Value::List(records)) = body.get_mut(key) else {
            bail!("missing structure block entities")
        };
        let changes =
            self.positions
                .changed_records(records, chunk, "structure block", |tags| {
                    Ok(!mode.matches(tags)?)
                })?;
        for &index in &changes {
            let Value::Compound(tags) = &mut records[index] else {
                unreachable!()
            };
            let next = mode.for_record(tags)?;
            tags.insert("mode".into(), Value::String(next.into()));
        }
        Ok(!changes.is_empty())
    }
}
