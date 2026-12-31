//! Explicit desktop defaults. A preset contains display options only. Never
//! put world paths, selections, pasted data or pending changes into a preset.
//! The optional starting directory is an independent preference.
use super::{Grid, Settings, Studio, VerticalView, coordinates::Coordinates};
use crate::threads::Limits;
use anyhow::{Context, Result, bail, ensure};
use mca_selector::{
    groovy::WorldDefaults,
    overlay::Metric,
    tiles::{Display, cache_path},
};
use rusqlite::{Connection, OpenFlags, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

#[path = "window_placement.rs"]
pub(crate) mod placement;

#[path = "dimension_view.rs"]
mod dimension_view;
pub(crate) use dimension_view::{DimensionView, Views};

#[derive(Debug)]
pub(super) enum SaveFailure {
    Database,
    Folder,
}

impl std::fmt::Display for SaveFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Database => "Writing settings.sqlite",
            Self::Folder => "The selected saves folder is missing or inaccessible",
        })
    }
}

impl std::error::Error for SaveFailure {}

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
    #[serde(default)]
    coordinates_hidden: bool,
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
    presets: Vec<mca_selector::overlay::Preset>,
    #[serde(default)]
    structures: bool,
    #[serde(default)]
    banners: bool,
    #[serde(default)]
    hidden: std::collections::BTreeSet<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    hidden_groups: Vec<String>,
}

// SQLite can check the byte count from the record header, before fetching
// any overflow pages for an oversized preference.
const READ_BODY: &str = "SELECT body FROM preferences
    WHERE key=?1 AND octet_length(body) <= ?2";

fn read_only(path: &Path) -> Result<Option<Connection>> {
    if !path.try_exists()? {
        return Ok(None);
    }
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    db.busy_timeout(Duration::from_millis(30))?;
    Ok(Some(db))
}

// Acquire one consistent snapshot before starting GPUI. Reuse a single
// indexed statement and avoid loading per-dimension presets at startup.
// All locks are released before we parse JSON or initialize the worker pool.
#[derive(Default)]
pub(super) struct Snapshot {
    pub window: Option<String>,
    language: Option<String>,
    threads: Option<String>,
    folder: Option<PathBuf>,
    timing: bool,
    map: Option<String>,
    issues: Vec<String>,
}

impl Snapshot {
    pub fn load() -> Result<Self> {
        Self::read(&Defaults::path()?)
    }

    fn read(path: &Path) -> Result<Self> {
        let Some(mut db) = read_only(path)? else {
            return Ok(Self::default());
        };
        let tx = db.transaction()?;
        let mut statement = tx.prepare(READ_BODY)?;
        let mut issues = Vec::new();
        let mut read = |key: &str, max_bytes: i64| {
            use rusqlite::Error::{FromSqlConversionFailure, InvalidColumnType, Utf8Error};
            // Isolate malformed values, but propagate database and I/O errors.
            match statement
                .query_row((key, max_bytes), |row| row.get::<_, String>(0))
                .optional()
            {
                Err(
                    err @ (FromSqlConversionFailure(0, ..)
                    | InvalidColumnType(0, ..)
                    | Utf8Error(0, _)),
                ) => {
                    issues.push(format!("{key}: {err}"));
                    Ok(None)
                }
                result => result,
            }
        };
        Ok(Self {
            threads: read("threads-v1", 128)?,
            window: read(placement::KEY, 512)?,
            language: read("language", 8)?,
            // Never probe a disconnected drive to restore the picker.
            folder: read("saves-folder", 131072)?
                .filter(|s| !s.contains('\0') && Path::new(s).is_absolute())
                .map(PathBuf::from),
            timing: read("desktop-timing", 1)?.as_deref() == Some("1"),
            map: read("map-v1", 65536)?,
            issues,
        })
    }

    pub fn limits(&self) -> Result<Limits> {
        self.threads
            .as_deref()
            .map(serde_json::from_str::<Limits>)
            .transpose()?
            .unwrap_or_default()
            .validate()
    }

    fn language(&self) -> Result<Option<usize>> {
        self.language
            .as_deref()
            .map(crate::language::index)
            .transpose()
    }

    fn view(&self) -> Result<Option<Defaults>> {
        Ok(self.map.as_deref().map(serde_json::from_str).transpose()?)
    }

    pub fn startup_limits(&mut self) -> Limits {
        self.limits().unwrap_or_else(|err| {
            self.issues.push(format!("threads-v1: {err:#}"));
            Limits::default()
        })
    }

    pub fn apply(self, studio: &mut Studio) -> Result<()> {
        self.apply_with(studio, || crate::trace::Trace::open(true))
    }

    // These records are saved independently. A bad record should never
    // mask another, and restoring a view must succeed as a whole.
    fn apply_with(
        mut self,
        studio: &mut Studio,
        open_log: impl FnOnce() -> Result<crate::trace::Trace>,
    ) -> Result<()> {
        match self.language() {
            Ok(Some(index)) => super::ui_language::set(index),
            Ok(None) => {}
            Err(err) => self.issues.push(format!("language: {err:#}")),
        }
        match self
            .view()
            .and_then(|view| view.map(Defaults::restore).transpose())
        {
            Ok(Some(view)) => {
                (studio.map, studio.display, studio.height, studio.grid) = view;
                studio.world_defaults = Some(studio.map.script_defaults(studio.display));
            }
            Ok(None) => {}
            Err(err) => self.issues.push(format!("map-v1: {err:#}")),
        }
        studio.tools.saves_folder = self.folder.map(Into::into);
        if studio.timing.is_none() && self.timing {
            match open_log() {
                Ok(log) => studio.set_timing(Some(log)),
                Err(err) => self.issues.push(format!("cli.log: {err:#}")),
            }
        }
        ensure!(self.issues.is_empty(), "{}", self.issues.join("\n"));
        Ok(())
    }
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
            coordinates_hidden: map.coordinates_hidden,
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
            presets: map.presets.to_vec(),
            hues: overlay.hues(),
            structures: map.structures,
            banners: map.banners,
            hidden: map.hidden.clone(),
            hidden_groups: map.hidden_groups.names(),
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
        let mut settings = Settings {
            style: self.style,
            presets: self.presets.try_into()?,
            hues: super::overlay_presets::hue_fields(self.hues),
            java_keys: self.java_keys,
            coordinates: Coordinates::parse(&self.coordinates)?,
            coordinates_hidden: self.coordinates_hidden,
            active: self.active,
            structures: self.structures,
            banners: self.banners,
            hidden: self.hidden,
            hidden_groups: mca_selector::structures::HiddenGroups::from_names(&self.hidden_groups),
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
        settings.apply_overlay()?;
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
    fn save_path() -> Result<PathBuf> {
        Self::path().context(SaveFailure::Database)
    }
    fn read_body(path: &Path, key: &str, max_bytes: i64) -> Result<Option<String>> {
        let Some(db) = read_only(path)? else {
            return Ok(None);
        };
        Ok(db
            .query_row(READ_BODY, (key, max_bytes), |row| row.get(0))
            .optional()?)
    }
    pub fn save_limits(limits: Limits) -> Result<()> {
        Self::store(
            &Self::save_path()?,
            "threads-v1",
            &serde_json::to_string(&limits.validate()?)?,
        )
    }
    fn write(self, path: &Path) -> Result<Arc<WorldDefaults>> {
        let body = serde_json::to_string(&self)?;
        ensure!(body.len() <= 65536, "Too many saved filters");
        // Use the same validated view as a future launch. The UI may have
        // changed by the time SQLite commits this snapshot.
        let (map, display, _, _) = self.restore()?;
        Self::store(path, "map-v1", &body)?;
        Ok(map.script_defaults(display))
    }
    fn store(path: &Path, key: &str, body: &str) -> Result<()> {
        Self::upsert(path, key, body).context(SaveFailure::Database)
    }
    fn upsert(path: &Path, key: &str, body: &str) -> Result<()> {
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
        Self::write_folder(&Self::save_path()?, folder)
    }
    pub fn save_timing(enabled: bool) -> Result<()> {
        Self::store(
            &Self::save_path()?,
            "desktop-timing",
            if enabled { "1" } else { "0" },
        )
    }
    fn write_folder(db: &Path, folder: Option<&Path>) -> Result<()> {
        let text = match folder {
            Some(dir) => {
                ensure!(dir.is_absolute() && dir.is_dir(), SaveFailure::Folder);
                dir.to_str()
                    .ok_or_else(|| anyhow::anyhow!("Saves folder is not valid Unicode"))?
            }
            None => "",
        };
        ensure!(text.len() <= 131072, "Saves folder path too long");
        Self::store(db, "saves-folder", text)
    }
    pub fn save_language(code: &str) -> Result<()> {
        Self::store(&Self::save_path()?, "language", code)
    }
    pub fn save(self) -> Result<Arc<WorldDefaults>> {
        self.write(&Self::save_path()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mca_selector::overlay::Overlay;
    #[gpui::test]
    fn scripts_see_only_committed_view_defaults(cx: &mut gpui::TestAppContext) {
        use crate::jobs::{Message, Update};

        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("settings.sqlite");
        let (view, cx) = cx.add_window_view(|win, cx| Studio::empty(None, win, cx));
        view.update(cx, |s, cx| {
            assert!(s.world_defaults.is_none());
            let mut map = Settings::default();
            map.style.level = 8;
            map.style.color = "#34567881".into();
            let terrain = Display {
                view: VerticalView::Caves(-21),
                ..Display::default()
            };
            let captured = Defaults::capture(&map, terrain, -21, s.grid).unwrap();
            let saved = captured.write(&db).unwrap();
            assert_eq!(saved, map.script_defaults(terrain));
            assert_eq!(saved.style.detail_rgba, 0x34567881);

            // A different view is active when the write completes.
            s.display.view = VerticalView::Layer(100);
            s.inbox
                .push_back(Message::Job(Ok(Update::WorldDefaults(saved.clone()))));
            s.poll(cx);
            assert_eq!(s.world_defaults.as_ref(), Some(&saved));
            assert_eq!(s.display.view, VerticalView::Layer(100));

            let next = Defaults::capture(&s.map, s.display, 100, s.grid).unwrap();
            let failed = next.write(dir.path()).map(Update::WorldDefaults);
            assert!(failed.is_err());
            s.inbox.push_back(Message::Job(failed));
            s.poll(cx);
            assert!(s.error);
            assert_eq!(s.world_defaults.as_ref(), Some(&saved));
            let snapshot = Snapshot::read(&db).unwrap().view().unwrap().unwrap();
            let (map, display, _, _) = snapshot.restore().unwrap();
            assert_eq!(map.script_defaults(display), saved);
        });
    }

    #[gpui::test]
    fn launch_uses_the_snapshot_after_the_file_moves(cx: &mut gpui::TestAppContext) {
        use super::super::{Launch, ui_language};
        use crate::recent::Recent;

        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.sqlite");
        Defaults::capture(
            &Settings::default(),
            Display::default(),
            72,
            Grid::both(false),
        )
        .unwrap()
        .write(&file)
        .unwrap();
        Defaults::store(&file, "language", "fr_FR").unwrap();
        Defaults::store(&file, "threads-v1", r#"{"process":3,"write":2}"#).unwrap();
        Defaults::write_folder(&file, Some(dir.path())).unwrap();
        let data = Snapshot::read(&file).unwrap();
        std::fs::rename(file, dir.path().join("old.sqlite")).unwrap();

        let recent = Recent {
            path: dir.path().join("offline"),
            dimension: "overworld".into(),
            folder: None,
            inputs: Default::default(),
        };
        let previous = ui_language::current();
        let language = crate::language::index("de_DE").unwrap();
        let launch = Launch {
            startup: None,
            language: Some(language),
            limits: data.limits().unwrap().override_with(Limits {
                process: Some(5),
                write: None,
                max_loaded_files: None,
            }),
            trace: None,
            preferences: Ok(data),
            recent: vec![recent.clone()],
        };
        let (view, cx) = cx.add_window_view(move |win, cx| Studio::new(launch, win, cx));
        view.read_with(cx, |s, _| {
            assert!(!s.error && s.world.is_none() && s.timing.is_none());
            assert_eq!(s.recent, [recent]);
            assert_eq!(s.tools.saves_folder.as_deref(), Some(dir.path()));
            assert_eq!(s.height, 72);
            assert_eq!(
                s.world_defaults.as_ref().unwrap(),
                &s.map.script_defaults(s.display)
            );
            assert!(s.grid == Grid::both(false));
            assert_eq!(s.processing.process, "5");
            assert_eq!(s.processing.active.writers(), 2);
            assert_eq!(s.processing.files, "1");
            assert_eq!(ui_language::current(), language);
        });
        ui_language::set(previous);
    }

    #[gpui::test]
    fn broken_locale_keeps_the_view_and_folder_and_respects_launch_language(
        cx: &mut gpui::TestAppContext,
    ) {
        use super::super::{Launch, ui_language};
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("settings.sqlite");
        Defaults::capture(
            &Settings::default(),
            Display::default(),
            117,
            Grid::both(false),
        )
        .unwrap()
        .write(&db)
        .unwrap();
        Defaults::write_folder(&db, Some(dir.path())).unwrap();
        Defaults::store(&db, "language", "xx_YY").unwrap();
        let bytes = std::fs::read(&db).unwrap();
        let previous = ui_language::current();
        let language = crate::language::index("de_DE").unwrap();
        let launch = Launch {
            startup: None,
            language: Some(language),
            limits: Limits::default(),
            trace: None,
            preferences: Snapshot::read(&db),
            recent: Vec::new(),
        };
        let (view, cx) = cx.add_window_view(move |win, cx| Studio::new(launch, win, cx));
        view.read_with(cx, |s, _| {
            assert_eq!(s.height, 117);
            assert!(s.grid == Grid::both(false));
            assert_eq!(s.tools.saves_folder.as_deref(), Some(dir.path()));
            assert_eq!(ui_language::current(), language);
            assert!(s.error && s.status.contains("xx_YY"));
            assert!(
                s.status
                    .starts_with(ui_language::tr("Could not load some settings."))
            );
        });
        ui_language::set(previous);
        assert!(std::fs::read(&db).unwrap() == bytes);
    }

    #[gpui::test]
    fn timing_failure_keeps_the_view_and_reports_other_invalid_settings(
        cx: &mut gpui::TestAppContext,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("settings.sqlite");
        Defaults::capture(
            &Settings::default(),
            Display::default(),
            117,
            Grid::both(false),
        )
        .unwrap()
        .write(&db)
        .unwrap();
        Defaults::store(&db, "threads-v1", "{").unwrap();
        Defaults::store(&db, "desktop-timing", "1").unwrap();
        // A TEXT column can hold invalid UTF-8 even in a STRICT table.
        Connection::open(&db)
            .unwrap()
            .execute(
                "INSERT INTO preferences VALUES('language',CAST(x'FF' AS TEXT))",
                [],
            )
            .unwrap();
        let mut data = Snapshot::read(&db).unwrap();
        assert_eq!(data.startup_limits(), Limits::default());
        let (view, cx) = cx.add_window_view(|win, cx| Studio::empty(None, win, cx));
        view.update(cx, |s, _| {
            let err = data
                .apply_with(s, || anyhow::bail!("log access denied"))
                .unwrap_err();
            assert_eq!(s.height, 117);
            assert!(s.grid == Grid::both(false));
            assert!(s.timing.is_none());
            let details = err.to_string();
            for key in ["language", "threads-v1", "cli.log: log access denied"] {
                assert!(details.contains(key), "{details}");
            }
        });
    }

    #[gpui::test]
    fn invalid_view_is_atomic_and_does_not_skip_other_defaults(cx: &mut gpui::TestAppContext) {
        use super::super::ui_language;
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("settings.sqlite");
        let mut map = Defaults::capture(
            &Settings::default(),
            Display::default(),
            117,
            Grid::both(false),
        )
        .unwrap();
        map.metric = "unsupported".into();
        let body = serde_json::to_string(&map).unwrap();
        assert!(map.write(&db).is_err());
        assert!(!db.exists());
        Defaults::store(&db, "map-v1", &body).unwrap();
        Defaults::store(&db, "language", "fr_FR").unwrap();
        Defaults::write_folder(&db, Some(dir.path())).unwrap();
        let data = Snapshot::read(&db).unwrap();
        let previous = ui_language::current();
        let (view, cx) = cx.add_window_view(|win, cx| Studio::empty(None, win, cx));
        view.update(cx, |s, _| {
            let height = s.height;
            let grid = s.grid;
            let err = data
                .apply_with(s, || panic!("timing is disabled"))
                .unwrap_err();
            assert!(err.to_string().contains("map-v1"));
            assert_eq!(s.height, height);
            assert!(s.world_defaults.is_none());
            assert!(s.grid == grid);
            assert_eq!(s.tools.saves_folder.as_deref(), Some(dir.path()));
            assert_eq!(
                ui_language::current(),
                crate::language::index("fr_FR").unwrap()
            );
        });
        ui_language::set(previous);
    }

    #[test]
    fn failed_writes_leave_previous_settings_intact_and_localize_the_hint() -> Result<()> {
        use super::super::{error_details::job_error, ui_language};
        let dir = tempfile::tempdir()?;
        let db = dir.path().join("settings.sqlite");
        Defaults::store(&db, "language", "fr_FR")?;
        Defaults::write_folder(&db, Some(dir.path()))?;
        Connection::open(&db)?.execute_batch(
            "CREATE TRIGGER fail_save BEFORE UPDATE ON preferences
             BEGIN SELECT RAISE(ABORT, '設定 · Save CSV'); END;",
        )?;
        let rejected = Defaults::store(&db, "language", "en_GB").unwrap_err();
        assert!(
            rejected.is::<rusqlite::Error>() && rejected.to_string().contains("settings.sqlite")
        );
        assert!(format!("{rejected:#}").contains("設定 · Save CSV"));
        let missing = Defaults::write_folder(&db, Some(&dir.path().join("gone"))).unwrap_err();
        let saved = Snapshot::read(&db)?;
        assert_eq!(saved.language.as_deref(), Some("fr_FR"));
        assert_eq!(saved.folder.as_deref(), Some(dir.path()));
        let previous = ui_language::current();
        for (index, lang) in crate::language::LANGUAGES.iter().enumerate() {
            ui_language::set(index);
            for (err, key) in [
                (&rejected, "Could not save settings."),
                (&missing, "Choose an existing saves folder."),
            ] {
                let text = job_error(err);
                let (hint, details) = text.split_once('\n').unwrap();
                assert_eq!(hint, ui_language::tr(key));
                assert_eq!(hint == key, index == 0, "{}", lang.code);
                assert_eq!(details, format!("{err:#}"));
                let raw = anyhow::Error::msg(details.to_owned());
                assert_eq!(job_error(&raw), details);
            }
        }
        ui_language::set(previous);
        Ok(())
    }

    #[test]
    fn startup_snapshot_is_bounded_read_only_and_does_not_hold_the_database() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("settings.sqlite");
        let missing = Snapshot::read(&file)?;
        assert!(missing.window.is_none() && missing.folder.is_none() && missing.view()?.is_none());
        assert!(!file.exists());

        let saved = Defaults::capture(
            &Settings::default(),
            Display::default(),
            60,
            Grid::both(true),
        )?;
        saved.write(&file)?;
        Defaults::store(&file, "threads-v1", r#"{"process":3,"write":2}"#)?;
        Defaults::store(&file, placement::KEY, "window")?;
        Defaults::store(&file, "language", "fr_FR")?;
        Defaults::store(&file, "desktop-timing", "1")?;
        Defaults::write_folder(&file, Some(dir.path()))?;
        Defaults::store(&file, "dimension:unrelated", &"x".repeat(131073))?;
        let original = std::fs::read(&file)?;
        let first = Snapshot::read(&file)?;
        assert!(std::fs::read(&file)? == original);

        // The launch data must stay usable after another instance changes
        // or removes the settings file. Limits are bytes, not characters.
        for (key, value) in [
            ("map-v1", "x".repeat(65537)),
            ("threads-v1", "x".repeat(129)),
            (placement::KEY, "x".repeat(513)),
            ("language", "雪".repeat(3)),
            ("desktop-timing", "10".into()),
            ("saves-folder", "x".repeat(131073)),
        ] {
            Defaults::store(&file, key, &value)?;
        }
        let next = Snapshot::read(&file)?;
        assert!(next.map.is_none() && next.threads.is_none() && next.window.is_none());
        assert!(next.language.is_none() && next.folder.is_none() && !next.timing);
        std::fs::rename(&file, dir.path().join("moved.sqlite"))?;
        assert_eq!(
            first.limits()?,
            Limits {
                process: Some(3),
                write: Some(2),
                max_loaded_files: None,
            }
        );
        assert_eq!(first.language()?, Some(crate::language::index("fr_FR")?));
        assert_eq!(first.window.as_deref(), Some("window"));
        assert_eq!(first.folder.as_deref(), Some(dir.path()));
        assert!(first.timing);
        assert_eq!(first.view()?.unwrap().height, 60);
        Ok(())
    }

    #[test]
    fn timing_requires_an_explicit_desktop_opt_in() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let db = tmp.path().join("settings.sqlite");
        assert!(!Snapshot::read(&db)?.timing);
        assert!(!db.exists());
        for (value, expected) in [("1", true), ("0", false), ("2", false), ("10", false)] {
            Defaults::store(&db, "desktop-timing", value)?;
            assert_eq!(Snapshot::read(&db)?.timing, expected);
            assert!(Snapshot::read(&db)?.view()?.is_none());
        }
        Ok(())
    }

    #[test]
    fn picker_preference_survives_missing_drives_and_resets_independently() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let db = tmp.path().join("settings.sqlite");
        let dir = tmp.path().join("保存したワールド 1");
        assert_eq!(Snapshot::read(&db)?.folder, None);
        assert!(!db.exists());
        std::fs::create_dir(&dir)?;
        Defaults::write_folder(&db, Some(&dir))?;
        Defaults::store(&db, "language", "de_DE")?;
        assert_eq!(Snapshot::read(&db)?.folder.as_deref(), Some(dir.as_path()));
        std::fs::rename(&dir, tmp.path().join("away"))?;
        assert!(Defaults::write_folder(&db, Some(&dir)).is_err());
        assert_eq!(Snapshot::read(&db)?.folder, Some(dir));
        Defaults::write_folder(&db, None)?;
        assert_eq!(Snapshot::read(&db)?.folder, None);
        assert_eq!(
            Snapshot::read(&db)?.language()?,
            Some(crate::language::index("de_DE")?)
        );
        Defaults::store(&db, "saves-folder", "relative/path")?;
        assert_eq!(Snapshot::read(&db)?.folder, None);
        assert!(Snapshot::read(&db)?.view()?.is_none());
        Ok(())
    }

    #[test]
    fn thread_overrides_are_independent_of_view_and_language() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let path = tmp.path().join("defaults.sqlite");
        assert_eq!(Snapshot::read(&path)?.limits()?, Limits::default());
        assert!(!path.exists());
        Defaults::store(
            &path,
            "threads-v1",
            r#"{"process":3,"write":1,"max_loaded_files":7}"#,
        )?;
        Defaults::store(&path, "language", "de_DE")?;
        assert!(Snapshot::read(&path)?.view()?.is_none());
        let saved = Snapshot::read(&path)?.limits()?;
        let override_process = saved.override_with(Limits {
            process: Some(8),
            write: None,
            max_loaded_files: None,
        });
        assert_eq!(
            override_process,
            Limits {
                process: Some(8),
                write: Some(1),
                max_loaded_files: Some(7),
            }
        );
        let override_write = saved.override_with(Limits {
            process: None,
            write: Some(6),
            max_loaded_files: None,
        });
        assert_eq!(
            override_write,
            Limits {
                process: Some(3),
                write: Some(6),
                max_loaded_files: Some(7),
            }
        );
        assert_eq!(Snapshot::read(&path)?.limits()?, saved);
        Defaults::store(&path, "threads-v1", r#"{"max_loaded_files":129}"#)?;
        assert!(Snapshot::read(&path)?.limits().is_err());
        Defaults::store(&path, "threads-v1", r#"{"max_loaded_files":0}"#)?;
        assert_eq!(Snapshot::read(&path)?.limits()?.loaded_files(), 0);
        Defaults::store(&path, "threads-v1", r#"{"process":1024,"write":0}"#)?;
        assert!(Snapshot::read(&path)?.limits().is_err());
        assert_eq!(
            Snapshot::read(&path)?.language()?,
            Some(crate::language::index("de_DE")?)
        );
        Ok(())
    }

    #[test]
    fn save_reopen_and_replace_view() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let path = tmp.path().join("defaults.sqlite");
        assert!(Snapshot::read(&path)?.view()?.is_none());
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
            coordinates_hidden: true,
            structures: true,
            banners: true,
            hidden: ["monument".into()].into(),
            hidden_groups: Default::default(),
            show_groups: true,
            active: true,
            open: true,
            section: super::super::map_controls::Section::Style,
            java_keys: true,
            overlay: Overlay::preset(Metric::Blocks).with_smoothing(true),
            applied_caption: None,
            data: "stone,dirt".into(),
            parked_script: Some("x + z".into()),
            low: "15".into(),
            high: "400".into(),
            jump: "16 32".into(),
            presets: Default::default(),
            preset_page: 0,
            selected_preset: None,
            hues: Some(["0.875".into(), "0.12".into()]),
        };
        map.remember()?;
        map.hidden_groups.toggle("shipwreck");
        map.presets.toggle(0);
        let display = Display {
            view: VerticalView::Caves(-16),
            altitude: false,
            ..Default::default()
        };
        Defaults::store(&path, "language", "ja_JP")?;
        assert!(Snapshot::read(&path)?.view()?.is_none());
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
        let lang = Snapshot::read(&path)?.language()?.unwrap();
        assert_eq!(crate::language::LANGUAGES[lang].code, "ja_JP");
        let (a, b, height, grid) = Snapshot::read(&path)?.view()?.unwrap().restore()?;
        assert_eq!(a.overlay, map.parsed()?);
        assert_eq!(a.applied_caption.as_deref(), Some("stone,dirt"));
        assert!(a.parked_script.is_none());
        assert_eq!(a.style, map.style);
        assert_eq!(a.hues, map.hues);
        assert_eq!(a.presets, map.presets);
        assert_eq!(a.coordinates, Coordinates::Edge);
        assert_eq!(a.visible_coordinates(), Coordinates::Off);
        let mut legacy = serde_json::to_value(Snapshot::read(&path)?.view()?.unwrap())?;
        legacy.as_object_mut().unwrap().remove("coordinates_hidden");
        let legacy: Defaults = serde_json::from_value(legacy)?;
        assert_eq!(legacy.restore()?.0.visible_coordinates(), Coordinates::Edge);
        assert!(a.overlay.smooth);
        assert!(a.structures && a.banners && a.hidden.contains("monument"));
        assert!(a.hidden_groups.hides("shipwreck_beached") && !a.show_groups);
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
        let (a, b, _, grid) = Snapshot::read(&path)?.view()?.unwrap().restore()?;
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
        assert!(Snapshot::read(&path).is_err());
        assert_eq!(std::fs::read(path)?, b"bad sqlite");
        Ok(())
    }
}
