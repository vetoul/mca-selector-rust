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
    fn from_overlay(overlay: &Overlay, data: String) -> Self {
        Self {
            metric: overlay.metric,
            low: overlay.low,
            high: overlay.high,
            data,
            hues: overlay.hues(),
            smooth: overlay.smooth,
            enabled: true,
        }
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
        ensure!(data.len() <= 4096, "Overlay data exceeds 4096 bytes");
        let preset = Preset::from_overlay(style, data.to_owned());
        let overlay = preset.build()?;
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
