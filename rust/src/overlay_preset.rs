//! Shared, validated display presets for the editor and trusted script workers.
//! A live map can compare its snapshot on each frame without copying the data.
use super::{Metric, Overlay};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::{ops::Deref, sync::Arc};

const LIMIT: usize = 64;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Preset {
    pub metric: Metric,
    pub low: i64,
    pub high: i64,
    pub data: String,
    hues: Option<(f32, f32)>,
    smooth: bool,
    pub enabled: bool,
}

impl Preset {
    fn prepare(style: &Overlay, data: &str) -> Result<(Self, Overlay)> {
        ensure!(data.len() <= 4096, "Overlay data exceeds 4096 bytes");
        let preset = Self {
            metric: style.metric,
            low: style.low,
            high: style.high,
            data: data.to_owned(),
            hues: style.hues(),
            smooth: style.smooth,
            enabled: true,
        };
        let overlay = preset.build()?;
        Ok((preset, overlay))
    }

    pub fn build(&self) -> Result<Overlay> {
        ensure!(self.metric != Metric::Script, "Scripts are session only");
        ensure!(self.data.len() <= 4096, "Overlay data exceeds 4096 bytes");
        let overlay = Overlay::parse(
            self.metric,
            &self.low.to_string(),
            &self.high.to_string(),
            self.hues,
        )?
        .with_smoothing(self.smooth);
        if self.metric.default_data().is_some() {
            overlay.with_data(&self.data)
        } else {
            ensure!(self.data.is_empty(), "Unexpected overlay data");
            Ok(overlay)
        }
    }

    pub fn matches(&self, overlay: &Overlay, data: &str) -> bool {
        self.metric == overlay.metric
            && self.low == overlay.low
            && self.high == overlay.high
            && self.data == data
            && self.smooth == overlay.smooth
            && self.hues == overlay.hues()
    }

    pub(crate) fn hues(&self) -> Option<(f32, f32)> {
        self.hues
    }

    fn same_range(&self, other: &Self) -> bool {
        self.metric == other.metric
            && self.low == other.low
            && self.high == other.high
            && self.hues == other.hues
            && self.smooth == other.smooth
            && self.data == other.data
    }
}

#[derive(Clone, Debug, Default)]
pub struct Presets(Arc<Vec<Preset>>);

impl Deref for Presets {
    type Target = [Preset];

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl PartialEq for Presets {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0) || self.0 == other.0
    }
}

// All entries pass Overlay::parse before insertion, so hues cannot be NaN.
impl Eq for Presets {}

impl TryFrom<Vec<Preset>> for Presets {
    type Error = anyhow::Error;

    fn try_from(list: Vec<Preset>) -> Result<Self> {
        ensure!(list.len() <= LIMIT, "Too many saved overlays");
        for (i, preset) in list.iter().enumerate() {
            preset.build()?;
            ensure!(
                !list[..i].iter().any(|p| p.same_range(preset)),
                "Duplicate saved overlay"
            );
        }
        Ok(Self(Arc::new(list)))
    }
}

impl Presets {
    pub fn remember(&mut self, style: &Overlay, data: &str) -> Result<Overlay> {
        let (preset, overlay) = Preset::prepare(style, data)?;
        if let Some(i) = self.iter().position(|p| p.same_range(&preset)) {
            if !self[i].enabled {
                self.toggle(i);
            }
        } else {
            ensure!(self.len() < LIMIT, "Remove a preset before adding another");
            Arc::make_mut(&mut self.0).push(preset);
        }
        Ok(overlay)
    }

    /// Update a range without changing its keyboard rotation order or enabled state.
    pub fn replace(&mut self, index: usize, style: &Overlay, data: &str) -> Result<Overlay> {
        ensure!(index < self.len(), "Choose a saved overlay");
        let (mut preset, overlay) = Preset::prepare(style, data)?;
        if self[index].same_range(&preset) {
            return Ok(overlay);
        }
        ensure!(
            !self.iter().any(|p| p.same_range(&preset)),
            "Duplicate saved overlay"
        );
        preset.enabled = self[index].enabled;
        Arc::make_mut(&mut self.0)[index] = preset;
        Ok(overlay)
    }

    pub fn toggle(&mut self, i: usize) {
        if i < self.len() {
            let p = &mut Arc::make_mut(&mut self.0)[i];
            p.enabled = !p.enabled;
        }
    }

    pub fn remove(&mut self, i: usize) {
        if i < self.len() {
            Arc::make_mut(&mut self.0).remove(i);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replace_preserves_disabled_slot_and_neighbours_at_capacity() -> Result<()> {
        let mut list = Presets::default();
        let mut style = Overlay::preset(Metric::Entities);
        for i in 1..=LIMIT {
            style.high = style.low + i as i64;
            list.remember(&style, "")?;
        }
        let index = LIMIT / 2;
        list.toggle(index);
        let original = list.clone();
        let blocks =
            Overlay::parse(Metric::Blocks, "1", "64", Some((0.8, 0.1)))?.with_smoothing(true);
        assert!(list.remember(&blocks, "sand").is_err());
        let overlay = list.replace(index, &blocks, "sand")?;
        assert_eq!(overlay, blocks.with_data("sand")?);
        assert_eq!(list[index].build()?, overlay);
        assert!(!list[index].enabled);
        assert_eq!(original[index].metric, Metric::Entities);
        assert_eq!(list[..index], original[..index]);
        assert_eq!(list[index + 1..], original[index + 1..]);
        assert_eq!(Presets::try_from(list.to_vec())?, list);
        Ok(())
    }

    #[test]
    fn unchanged_and_rejected_replacements_keep_the_snapshot() -> Result<()> {
        let mut list = Presets::default();
        let blocks = Overlay::preset(Metric::Blocks);
        let entities = Overlay::preset(Metric::Entities);
        list.remember(&blocks, "stone")?;
        list.remember(&entities, "")?;
        list.toggle(0);
        let original = list.clone();
        assert_eq!(list.replace(0, &blocks, "stone")?, blocks);
        assert!(list.replace(1, &blocks, "stone").is_err());
        assert!(list.replace(0, &entities, "").is_err());
        assert!(list.replace(2, &blocks, "sand").is_err());
        assert!(list.replace(0, &entities, "sand").is_err());
        assert!(list.replace(1, &blocks, &"a".repeat(4097)).is_err());
        let script = Overlay::preset(Metric::Script);
        assert!(list.replace(0, &script, "1").is_err());
        let mut invalid = blocks;
        invalid.high = invalid.low;
        assert!(list.replace(0, &invalid, "sand").is_err());
        assert!(Arc::ptr_eq(&list.0, &original.0));
        Ok(())
    }

    #[test]
    fn snapshots_are_shared_until_an_actual_change_and_never_contain_scripts() -> Result<()> {
        let mut list = Presets::default();
        let style = Overlay::preset(Metric::Blocks);
        list.remember(&style, "stone")?;
        let original = list.clone();
        list.toggle(4);
        list.remove(5);
        list.remember(&style, "stone")?;
        assert!(
            list.remember(&Overlay::preset(Metric::Script), "1")
                .is_err()
        );
        assert!(list.remember(&style, &"a".repeat(4097)).is_err());
        assert!(Arc::ptr_eq(&list.0, &original.0));
        list.toggle(0);
        assert_ne!(list, original);
        assert!(original[0].enabled);
        list.remember(&style, "stone")?;
        assert_eq!(list, original);
        let mut saved = list.to_vec();
        saved[0].hues = Some((f32::NAN, 0.));
        assert!(Presets::try_from(saved).is_err());
        list.remove(0);
        assert!(list.is_empty() && original.len() == 1);
        Ok(())
    }
}
