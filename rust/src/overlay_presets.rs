//! Apply and cycle the editor's saved overlay ranges.
use super::map_controls::Settings;
use anyhow::Result;
use mca_selector::overlay::{Metric, Overlay};

pub(super) fn hue_fields(hues: Option<(f32, f32)>) -> Option<[String; 2]> {
    hues.map(|(a, b)| [a.to_string(), b.to_string()])
}

impl Settings {
    pub fn install(&mut self, overlay: Overlay, data: String) {
        self.selected_preset = None;
        self.low = overlay.low.to_string();
        self.high = overlay.high.to_string();
        self.hues = hue_fields(overlay.hues());
        let script = self.take_script();
        if overlay.metric == Metric::Script {
            // Cycling back may reveal a partial edit. Only compile it on Apply.
            self.active = script.is_none();
            self.data = script.unwrap_or(data);
        } else {
            self.parked_script = script;
            self.data = data;
            self.active = true;
        }
        self.set_applied_overlay(overlay);
    }

    pub fn remember(&mut self) -> Result<()> {
        let style = self.style_only()?;
        let overlay = self.presets.remember(&style, &self.data)?;
        self.set_applied_overlay(overlay);
        self.selected_preset = self.matching_preset();
        self.active = true;
        Ok(())
    }

    pub fn choose(&mut self, index: usize) -> Result<()> {
        let Some(preset) = self.presets.get(index) else {
            return Ok(());
        };
        self.install(preset.build()?, preset.data.clone());
        self.selected_preset = Some(index);
        Ok(())
    }

    fn matching_preset(&self) -> Option<usize> {
        self.presets
            .iter()
            .position(|p| p.matches(&self.overlay, &self.data))
    }

    // A draft can change any of the fields used for equality. Keep O anchored
    // to the row being edited, even when Apply has updated the map.
    pub fn preset_cursor(&self) -> Option<usize> {
        self.selected_preset
            .filter(|&i| self.editing_preset(i))
            .or_else(|| self.matching_preset())
    }

    pub fn editing_preset(&self, index: usize) -> bool {
        self.selected_preset == Some(index)
            && self
                .presets
                .get(index)
                .is_some_and(|p| p.metric == self.overlay.metric)
    }

    pub fn update_preset(&mut self, index: usize) -> Result<()> {
        anyhow::ensure!(self.editing_preset(index), "Choose a saved overlay");
        let style = self.style_only()?;
        let overlay = self.presets.replace(index, &style, &self.data)?;
        self.set_applied_overlay(overlay);
        self.active = true;
        Ok(())
    }

    pub fn remove_preset(&mut self, index: usize) {
        self.presets.remove(index);
        self.selected_preset = self
            .selected_preset
            .filter(|&i| i != index)
            .map(|i| if i > index { i - 1 } else { i });
    }

    /// O rotates enabled variants of this metric in creation order.
    pub fn next_range(&self) -> Option<usize> {
        if !self.active {
            return None;
        }
        let count = self.presets.len();
        let cursor = self.preset_cursor();
        let first = cursor.map_or(0, |i| i + 1);
        (first..count).chain(0..cursor.unwrap_or(0)).find(|&i| {
            let p = &self.presets[i];
            p.enabled && p.metric == self.overlay.metric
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

#[cfg(test)]
mod tests {
    use super::*;
    use mca_selector::overlay::Presets;

    #[test]
    fn rotation_follows_the_selected_slot_during_edits() -> Result<()> {
        let mut map = Settings::default();
        map.install(Overlay::preset(Metric::Blocks), "stone".into());
        for block in ["stone", "sand", "dirt"] {
            map.data = block.into();
            map.remember()?;
        }
        map.choose(1)?;
        map.data = "clay".into();
        assert_eq!(map.next_range(), Some(2));
        map.apply_overlay()?;
        assert_eq!(map.next_range(), Some(2));
        map.presets.toggle(2);
        assert_eq!(map.next_range(), Some(0));
        map.presets.toggle(0);
        assert_eq!(map.next_range(), None);
        assert_eq!(map.presets[1].data, "sand");
        Ok(())
    }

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
        map.presets.toggle(1);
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
        for i in 0..map.presets.len() {
            if map.presets[i].enabled {
                map.presets.toggle(i);
            }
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
        assert!(Presets::try_from(vec![map.presets[0].clone(), p.clone()]).is_err());
        p.metric = Metric::Script;
        p.data = "1".into();
        assert!(Presets::try_from(vec![p]).is_err());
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
