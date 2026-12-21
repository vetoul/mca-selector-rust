//! User-defined overlay ranges. Store validated inputs only. Rendering and
//! statistics continue to use the same compiled Overlay as a manual edit.
use super::map_controls::Settings;
use anyhow::{Result, ensure};
use mca_selector::overlay::{Metric, Overlay};
use serde::{Deserialize, Serialize};

const LIMIT: usize = 64;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub(super) struct Preset {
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

    fn build(&self) -> Result<Overlay> {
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

    pub fn matches(&self, map: &Settings) -> bool {
        self.metric == map.overlay.metric
            && self.low == map.overlay.low
            && self.high == map.overlay.high
            && self.data == map.data
            && self.smooth == map.overlay.smooth
            && self.hues == map.overlay.hues()
    }
}

pub(super) fn validate(list: &[Preset]) -> Result<()> {
    ensure!(list.len() <= LIMIT, "Too many saved overlays");
    for (i, preset) in list.iter().enumerate() {
        preset.build()?;
        ensure!(
            !list[..i].iter().any(|p| p.same_range(preset)),
            "Duplicate saved overlay"
        );
    }
    Ok(())
}

pub(super) fn hue_fields(hues: Option<(f32, f32)>) -> Option<[String; 2]> {
    hues.map(|(a, b)| [a.to_string(), b.to_string()])
}

impl Settings {
    pub fn install(&mut self, overlay: Overlay, data: String) {
        self.low = overlay.low.to_string();
        self.high = overlay.high.to_string();
        self.hues = hue_fields(overlay.hues());
        let script = self.take_script();
        self.overlay = overlay;
        if self.overlay.metric == Metric::Script {
            // Cycling back may reveal a partial edit. Only compile it on Apply.
            self.active = script.is_none();
            self.data = script.unwrap_or(data);
        } else {
            self.parked_script = script;
            self.data = data;
            self.active = true;
        }
    }

    pub fn remember(&mut self) -> Result<()> {
        ensure!(
            self.overlay.metric != Metric::Script,
            "Scripts are session only"
        );
        ensure!(self.data.len() <= 4096, "Overlay data exceeds 4096 bytes");
        let overlay = self.parsed()?;
        let preset = Preset::from_overlay(&overlay, self.data.clone());
        if let Some(existing) = self.presets.iter_mut().find(|p| p.same_range(&preset)) {
            existing.enabled = true;
        } else {
            ensure!(
                self.presets.len() < LIMIT,
                "Remove a preset before adding another"
            );
            self.presets.push(preset);
        }
        self.overlay = overlay;
        self.active = true;
        Ok(())
    }

    pub fn choose(&mut self, index: usize) -> Result<()> {
        let Some(preset) = self.presets.get(index) else {
            return Ok(());
        };
        self.install(preset.build()?, preset.data.clone());
        Ok(())
    }

    /// O rotates enabled variants of this metric in creation order.
    pub fn next_range(&self) -> Option<usize> {
        if !self.active {
            return None;
        }
        let count = self.presets.len();
        let first = self
            .presets
            .iter()
            .position(|p| p.matches(self))
            .map_or(0, |i| i + 1);
        (first..first + count).map(|i| i % count).find(|&i| {
            let p = &self.presets[i];
            p.enabled && p.metric == self.overlay.metric && !p.matches(self)
        })
    }

    /// N advances through enabled metric groups. The last group wraps to
    /// terrain. The panel's Next button always exposes every built-in type.
    pub fn next_group(&self) -> Option<usize> {
        let mut take = !self.active;
        for metric in Metric::ALL {
            if take
                && let Some(index) = self
                    .presets
                    .iter()
                    .position(|p| p.enabled && p.metric == metric)
            {
                return Some(index);
            }
            take |= metric == self.overlay.metric;
        }
        None
    }
}

impl Preset {
    fn same_range(&self, other: &Self) -> bool {
        self.metric == other.metric
            && self.low == other.low
            && self.high == other.high
            && self.hues == other.hues
            && self.smooth == other.smooth
            && self.data == other.data
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rotate_variants_then_types_then_off() -> Result<()> {
        let mut map = Settings::default();
        assert_eq!(map.next_range(), None);
        map.remember()?;
        for max in ["1 hour", "2 hours"] {
            map.high = max.into();
            map.remember()?;
        }
        assert_eq!(map.presets.len(), 3);
        map.presets[1].enabled = false;
        assert_eq!(map.next_range(), Some(0));
        map.choose(0)?;
        assert_eq!(map.next_range(), Some(2));
        map.choose(2)?;
        assert_eq!(map.overlay.high, 144000);
        map.install(Overlay::preset(Metric::Blocks), "stone".into());
        map.remember()?;
        map.data = "dirt".into();
        map.remember()?;
        map.install(Overlay::preset(Metric::Timestamp), String::new());
        map.remember()?;
        assert_eq!(map.next_group(), Some(3));
        map.choose(3)?;
        assert_eq!(map.data, "stone");
        assert_eq!(map.next_range(), Some(4));
        map.choose(4)?;
        assert_eq!(map.data, "dirt");
        assert_eq!(map.next_group(), None);
        map.active = false;
        assert_eq!(map.next_range(), None);
        assert_eq!(map.next_group(), Some(0));
        for preset in &mut map.presets {
            preset.enabled = false;
        }
        assert_eq!(map.next_group(), None);
        map.remember()?;
        assert_eq!(map.presets.len(), 6);
        assert!(map.presets[4].enabled);
        Ok(())
    }

    #[test]
    fn reject_scripts_duplicates_and_bad_hues_before_restoring() -> Result<()> {
        let mut map = Settings::default();
        map.remember()?;
        let mut p = map.presets[0].clone();
        p.enabled = false;
        assert!(validate(&[map.presets[0].clone(), p.clone()]).is_err());
        p.metric = Metric::Script;
        p.data = "1".into();
        assert!(validate(&[p]).is_err());
        for text in ["NaN", "2", "-0.1", "abc", ""] {
            map.hues = Some([text.into(), "0".into()]);
            assert!(map.remember().is_err());
            assert_eq!(map.presets.len(), 1);
        }
        map.hues = Some(["0.12".into(), "0.875".into()]);
        map.overlay.smooth = true;
        map.remember()?;
        let saved = map.overlay.clone();
        assert_eq!(map.presets.len(), 2);
        map.choose(0)?;
        assert_eq!(map.overlay.hues(), None);
        map.choose(1)?;
        assert_eq!(map.overlay, saved);
        assert_eq!(map.overlay, map.parsed()?);
        map.install(Overlay::preset(Metric::Script), "1".into());
        assert!(map.remember().is_err());
        Ok(())
    }
}
