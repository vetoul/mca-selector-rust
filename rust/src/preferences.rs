//! Explicit desktop defaults. A preset contains display options only. Never
//! put world paths, selections, pasted data or pending changes into a preset.
//! The optional starting directory is an independent preference.
use super::{Grid, Settings, Studio, VerticalView, coordinates::Coordinates};
use crate::threads::Limits;
use anyhow::{Result, bail, ensure};
use mca_selector::{
    overlay::Metric,
    tiles::{Display, cache_path},
};
use rusqlite::{Connection, OpenFlags, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::{
    path::{Path, PathBuf},
    time::Duration,
};

#[path = "window_placement.rs"]
pub(crate) mod placement;

#[path = "dimension_view.rs"]
mod dimension_view;
pub(crate) use dimension_view::{DimensionView, Views};

#[derive(Serialize, Deserialize)]
pub(super) struct Defaults {
    // Older installations shared this switch between both grids.
    grid: bool,
    #[serde(default)]
    style: super::map_style::Style,
    #[serde(default)]
    chunk_grid: Option<bool>,
    #[serde(default)]
    java_keys: bool,
    coordinates: String,
    view: String,
    height: i32,
    shading: bool,
    water: bool,
    altitude: bool,
    metric: String,
    low: i64,
    high: i64,
    data: String,
    active: bool,
    #[serde(default)]
    smooth_overlay: bool,
    #[serde(default)]
    hues: Option<(f32, f32)>,
    #[serde(default)]
    presets: Vec<super::overlay_presets::Preset>,
    #[serde(default)]
    structures: bool,
    #[serde(default)]
    hidden: std::collections::BTreeSet<String>,
}

impl Defaults {
    pub fn capture(map: &Settings, display: Display, height: i32, grid: Grid) -> Result<Self> {
        ensure!(
            map.overlay.metric != Metric::Script,
            "Switch overlays before saving. Scripts are session only."
        );
        map.style.validate()?;
        let overlay = map.parsed()?;
        ensure!(map.data.len() <= 4096, "Overlay data exceeds 4096 bytes");
        Ok(Self {
            grid: grid.regions,
            style: map.style.clone(),
            chunk_grid: Some(grid.chunks),
            java_keys: map.java_keys,
            coordinates: map.coordinates.name().into(),
            view: match display.view {
                VerticalView::Surface => "top",
                VerticalView::Layer(_) => "layer",
                VerticalView::Below(_) => "below",
                VerticalView::Caves(_) => "caves",
            }
            .into(),
            height,
            shading: display.shading,
            water: display.water,
            altitude: display.altitude,
            metric: overlay.metric.name().into(),
            low: overlay.low,
            high: overlay.high,
            data: map.data.clone(),
            active: map.active,
            smooth_overlay: overlay.smooth,
            presets: map.presets.clone(),
            hues: overlay.hues(),
            structures: map.structures,
            hidden: map.hidden.clone(),
        })
    }
    fn restore(self) -> Result<(Settings, Display, i32, Grid)> {
        ensure!(
            super::height_control::HEIGHTS.contains(&self.height),
            "Invalid saved height"
        );
        ensure!(self.data.len() <= 4096, "Invalid saved overlay data");
        let view = match self.view.as_str() {
            "top" => VerticalView::Surface,
            "below" => VerticalView::Below(self.height),
            "layer" => VerticalView::Layer(self.height),
            "caves" => VerticalView::Caves(self.height),
            _ => bail!("Unknown saved view"),
        };
        let display = Display {
            view,
            shading: self.shading,
            water: self.water,
            altitude: self.altitude,
        };
        self.style.validate()?;
        super::overlay_presets::validate(&self.presets)?;
        let mut settings = Settings {
            style: self.style,
            presets: self.presets,
            hues: super::overlay_presets::hue_fields(self.hues),
            java_keys: self.java_keys,
            coordinates: Coordinates::parse(&self.coordinates)?,
            active: self.active,
            structures: self.structures,
            hidden: self.hidden,
            data: self.data,
            low: self.low.to_string(),
            high: self.high.to_string(),
            overlay: mca_selector::overlay::Overlay::preset(Metric::parse(&self.metric)?)
                .with_smoothing(self.smooth_overlay),
            ..Settings::default()
        };
        ensure!(
            settings.overlay.metric != Metric::Script,
            "Scripts are session only"
        );
        settings.overlay = settings.parsed()?;
        Ok((
            settings,
            display,
            self.height,
            Grid {
                regions: self.grid,
                chunks: self.chunk_grid.unwrap_or(self.grid),
            },
        ))
    }
    fn path() -> Result<PathBuf> {
        Ok(cache_path()?.with_file_name("settings.sqlite"))
    }
    fn read_body(path: &Path, key: &str, max_bytes: i64) -> Result<Option<String>> {
        if !path.try_exists()? {
            return Ok(None);
        }
        let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        db.busy_timeout(Duration::from_millis(30))?;
        Ok(db
            .query_row(
                "SELECT body FROM preferences WHERE key=?1 AND length(cast(body as blob)) <= ?2",
                (key, max_bytes),
                |row| row.get(0),
            )
            .optional()?)
    }
    fn read(path: &Path) -> Result<Option<Self>> {
        Ok(Self::read_body(path, "map-v1", 65536)?
            .map(|s| serde_json::from_str(&s))
            .transpose()?)
    }
    fn read_limits(path: &Path) -> Result<Limits> {
        Self::read_body(path, "threads-v1", 128)?
            .map(|s| serde_json::from_str::<Limits>(&s))
            .transpose()?
            .unwrap_or_default()
            .validate()
    }
    pub fn load_limits() -> Result<Limits> {
        Self::read_limits(&Self::path()?)
    }
    pub fn save_limits(limits: Limits) -> Result<()> {
        Self::store(
            &Self::path()?,
            "threads-v1",
            &serde_json::to_string(&limits.validate()?)?,
        )
    }
    fn write(&self, path: &Path) -> Result<()> {
        let body = serde_json::to_string(self)?;
        ensure!(body.len() <= 65536, "Too many saved filters");
        Self::store(path, "map-v1", &body)
    }
    fn store(path: &Path, key: &str, body: &str) -> Result<()> {
        let mut db = Connection::open(path)?;
        db.busy_timeout(Duration::from_secs(2))?;
        let txn = db.transaction()?;
        txn.execute_batch("CREATE TABLE IF NOT EXISTS preferences(key TEXT PRIMARY KEY, body TEXT NOT NULL) STRICT;")?;
        txn.execute(
            "INSERT INTO preferences(key,body) VALUES(?1,?2)
            ON CONFLICT(key) DO UPDATE SET body=excluded.body",
            [key, body],
        )?;
        txn.commit()?;
        Ok(())
    }
    pub fn set_saves_folder(folder: Option<&Path>) -> Result<()> {
        Self::write_folder(&Self::path()?, folder)
    }
    pub fn save_timing(enabled: bool) -> Result<()> {
        Self::store(
            &Self::path()?,
            "desktop-timing",
            if enabled { "1" } else { "0" },
        )
    }
    fn read_timing(db: &Path) -> Result<bool> {
        Ok(Self::read_body(db, "desktop-timing", 1)?.as_deref() == Some("1"))
    }
    fn write_folder(db: &Path, folder: Option<&Path>) -> Result<()> {
        let text = match folder {
            Some(dir) => {
                ensure!(
                    dir.is_absolute() && dir.is_dir(),
                    "Choose an existing saves folder"
                );
                dir.to_str()
                    .ok_or_else(|| anyhow::anyhow!("Saves folder is not valid Unicode"))?
            }
            None => "",
        };
        ensure!(text.len() <= 131072, "Saves folder path too long");
        Self::store(db, "saves-folder", text)
    }
    fn read_folder(db: &Path) -> Result<Option<PathBuf>> {
        // Keep disconnected paths available for display and reset. No filesystem
        // probes here, since this runs on the UI thread during startup.
        Ok(Self::read_body(db, "saves-folder", 131072)?
            .filter(|s| !s.contains('\0') && Path::new(s).is_absolute())
            .map(PathBuf::from))
    }
    pub fn save_language(code: &str) -> Result<()> {
        Self::store(&Self::path()?, "language", code)
    }
    fn read_language(path: &Path) -> Result<Option<usize>> {
        Self::read_body(path, "language", 8)?
            .as_deref()
            .map(crate::language::index)
            .transpose()
    }
    pub fn save(&self) -> Result<()> {
        self.write(&Self::path()?)
    }
    pub fn load(studio: &mut Studio) -> Result<()> {
        let path = Self::path()?;
        if let Some(index) = Self::read_language(&path)? {
            super::ui_language::set(index);
        }
        studio.tools.saves_folder = Self::read_folder(&path)?;
        if studio.timing.is_none() && Self::read_timing(&path)? {
            studio.set_timing(Some(crate::trace::Trace::open(true)?));
        }
        if let Some(saved) = Self::read(&path)? {
            (studio.map, studio.display, studio.height, studio.grid) = saved.restore()?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mca_selector::overlay::Overlay;
    #[test]
    fn timing_requires_an_explicit_desktop_opt_in() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let db = tmp.path().join("settings.sqlite");
        assert!(!Defaults::read_timing(&db)?);
        assert!(!db.exists());
        for (value, expected) in [("1", true), ("0", false), ("2", false), ("10", false)] {
            Defaults::store(&db, "desktop-timing", value)?;
            assert_eq!(Defaults::read_timing(&db)?, expected);
            assert!(Defaults::read(&db)?.is_none());
        }
        Ok(())
    }

    #[test]
    fn picker_preference_survives_missing_drives_and_resets_independently() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let db = tmp.path().join("settings.sqlite");
        let dir = tmp.path().join("保存したワールド 1");
        assert_eq!(Defaults::read_folder(&db)?, None);
        assert!(!db.exists());
        std::fs::create_dir(&dir)?;
        Defaults::write_folder(&db, Some(&dir))?;
        Defaults::store(&db, "language", "de_DE")?;
        assert_eq!(Defaults::read_folder(&db)?.as_deref(), Some(dir.as_path()));
        std::fs::rename(&dir, tmp.path().join("away"))?;
        assert!(Defaults::write_folder(&db, Some(&dir)).is_err());
        assert_eq!(Defaults::read_folder(&db)?, Some(dir));
        Defaults::write_folder(&db, None)?;
        assert_eq!(Defaults::read_folder(&db)?, None);
        assert_eq!(
            Defaults::read_language(&db)?,
            Some(crate::language::index("de_DE")?)
        );
        Defaults::store(&db, "saves-folder", "relative/path")?;
        assert_eq!(Defaults::read_folder(&db)?, None);
        assert!(Defaults::read(&db)?.is_none());
        Ok(())
    }

    #[test]
    fn thread_overrides_are_independent_of_view_and_language() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let path = tmp.path().join("defaults.sqlite");
        assert_eq!(Defaults::read_limits(&path)?, Limits::default());
        assert!(!path.exists());
        Defaults::store(&path, "threads-v1", r#"{"process":3,"write":1}"#)?;
        Defaults::store(&path, "language", "de_DE")?;
        assert!(Defaults::read(&path)?.is_none());
        let saved = Defaults::read_limits(&path)?;
        let override_process = saved.override_with(Limits {
            process: Some(8),
            write: None,
        });
        assert_eq!(
            override_process,
            Limits {
                process: Some(8),
                write: Some(1)
            }
        );
        let override_write = saved.override_with(Limits {
            process: None,
            write: Some(6),
        });
        assert_eq!(
            override_write,
            Limits {
                process: Some(3),
                write: Some(6)
            }
        );
        assert_eq!(Defaults::read_limits(&path)?, saved);
        Defaults::store(&path, "threads-v1", r#"{"process":1024,"write":0}"#)?;
        assert!(Defaults::read_limits(&path).is_err());
        assert_eq!(
            Defaults::read_language(&path)?,
            Some(crate::language::index("de_DE")?)
        );
        Ok(())
    }

    #[test]
    fn save_reopen_and_replace_view() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let path = tmp.path().join("defaults.sqlite");
        assert!(Defaults::read(&path)?.is_none());
        assert!(!path.exists());
        let mut map = Settings {
            style: super::super::map_style::Style {
                level: 8,
                budget: super::super::preview::Budget::MiB128,
                color: "#123456".into(),
                tints: ["#DB375688".into(), "000000".into(), "14ADEF".into()],
                background: crate::viewport::Backdrop::Purple,
                show_missing: false,
                smooth: true,
                marker: super::super::markers::MarkerStyle {
                    size: 48,
                    border: 3,
                },
            },
            coordinates: Coordinates::Edge,
            structures: true,
            hidden: ["monument".into()].into(),
            active: true,
            open: true,
            section: super::super::map_controls::Section::Style,
            java_keys: true,
            overlay: Overlay::preset(Metric::Blocks).with_smoothing(true),
            data: "stone,dirt".into(),
            parked_script: Some("x + z".into()),
            low: "15".into(),
            high: "400".into(),
            jump: "16 32".into(),
            presets: vec![],
            preset_page: 0,
            hues: Some(["0.875".into(), "0.12".into()]),
        };
        map.remember()?;
        map.presets[0].enabled = false;
        let display = Display {
            view: VerticalView::Caves(-16),
            altitude: false,
            ..Default::default()
        };
        Defaults::store(&path, "language", "ja_JP")?;
        assert!(Defaults::read(&path)?.is_none());
        Defaults::capture(
            &map,
            display,
            -16,
            Grid {
                chunks: true,
                regions: false,
            },
        )?
        .write(&path)?;
        let lang = Defaults::read_language(&path)?.unwrap();
        assert_eq!(crate::language::LANGUAGES[lang].code, "ja_JP");
        let (a, b, height, grid) = Defaults::read(&path)?.unwrap().restore()?;
        assert_eq!(a.overlay, map.parsed()?);
        assert!(a.parked_script.is_none());
        assert_eq!(a.style, map.style);
        assert_eq!(a.hues, map.hues);
        assert_eq!(a.presets, map.presets);
        assert_eq!(a.coordinates, Coordinates::Edge);
        assert!(a.overlay.smooth);
        assert!(a.structures && a.hidden.contains("monument"));
        assert!(a.java_keys && !a.open && a.active && !grid.regions && grid.chunks && !b.altitude);
        assert_eq!(a.jump, Settings::default().jump);
        assert_eq!((b.view, height), (display.view, -16));
        Defaults::capture(
            &Settings::default(),
            Display::default(),
            56,
            Grid::both(true),
        )?
        .write(&path)?;
        let (a, b, _, grid) = Defaults::read(&path)?.unwrap().restore()?;
        assert!(!a.active && grid == Grid::both(true));
        assert_eq!(b.view, VerticalView::Surface);
        Ok(())
    }
    #[test]
    fn saved_single_grid_option_restores_both_grids() -> Result<()> {
        for on in [true, false] {
            let settings =
                Defaults::capture(&Settings::default(), Display::default(), 56, Grid::both(on))?;
            let mut json = serde_json::to_value(settings)?;
            json.as_object_mut().unwrap().remove("chunk_grid");
            json.as_object_mut().unwrap().remove("style");
            assert_eq!(
                serde_json::from_value::<Defaults>(json.clone())?
                    .restore()?
                    .0
                    .style,
                Settings::default().style
            );
            assert_eq!(
                serde_json::from_value::<Defaults>(json)?.restore()?.3,
                Grid::both(on)
            );
        }
        Ok(())
    }
    #[test]
    fn reject_corrupt_preferences_before_installing() -> Result<()> {
        let defaults = || {
            Defaults::capture(
                &Settings::default(),
                Display::default(),
                56,
                Grid::both(true),
            )
            .unwrap()
        };
        let mut s = defaults();
        s.height = i32::MAX;
        assert!(s.restore().is_err());
        let mut s = defaults();
        s.low = s.high;
        assert!(s.restore().is_err());
        let mut s = defaults();
        s.coordinates = "unknown".into();
        assert!(s.restore().is_err());
        let tmp = tempfile::tempdir()?;
        let path = tmp.path().join("settings.sqlite");
        std::fs::write(&path, b"bad sqlite")?;
        assert!(Defaults::read(&path).is_err());
        assert_eq!(std::fs::read(path)?, b"bad sqlite");
        Ok(())
    }
}
