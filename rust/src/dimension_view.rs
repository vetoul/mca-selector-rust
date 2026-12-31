//! Opt-in view overrides keyed by the resolved terrain directory. All SQLite
//! access happens on the world-open or settings worker, never during a draw.
use super::{Defaults, Display, Grid, Metric, Settings, Studio};
use crate::{desktop::tr, jobs::Update};
use anyhow::{Result, ensure};
use md5::{Digest, Md5};
use rusqlite::{Connection, OpenFlags};
use std::{path::Path, time::Duration};

#[derive(Default)]
pub(crate) struct Views {
    pub(crate) saved: bool,
    // Keep the session appearance from before this dimension was opened.
    // A saved view stays local even if forgotten while still looking at it.
    scoped: bool,
    entry: Option<Box<DimensionView>>,
}

pub(crate) struct DimensionView {
    map: Settings,
    display: Display,
    height: i32,
    grid: Grid,
}

fn key(terrain: &Path) -> String {
    // A stable local lookup key. No source path in the preferences table.
    let digest = Md5::digest(terrain.as_os_str().as_encoded_bytes());
    format!(
        "dimension-view-v1:{:032x}",
        u128::from_be_bytes(digest.into())
    )
}

impl DimensionView {
    pub(crate) fn load(terrain: &Path) -> Result<Option<Box<Self>>> {
        Self::read(&Defaults::path()?, terrain)
    }

    fn read(db: &Path, terrain: &Path) -> Result<Option<Box<Self>>> {
        let Some(body) = Defaults::read_body(db, &key(terrain), 65536)? else {
            return Ok(None);
        };
        let saved: Defaults = serde_json::from_str(&body)?;
        let (map, display, height, grid) = saved.restore()?;
        Ok(Some(Box::new(Self {
            map,
            display,
            height,
            grid,
        })))
    }

    fn write(db: &Path, terrain: &Path, mut saved: Defaults) -> Result<()> {
        saved.presets.clear();
        saved.java_keys = false;
        saved.style.budget = Default::default();
        let body = serde_json::to_string(&saved)?;
        ensure!(body.len() <= 65536, "Too many saved filters");
        Defaults::store(db, &key(terrain), &body)
    }

    fn forget(db: &Path, terrain: &Path) -> Result<()> {
        if db.try_exists()? {
            let conn = Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
            conn.busy_timeout(Duration::from_secs(2))?;
            conn.execute("DELETE FROM preferences WHERE key=?1", [key(terrain)])?;
        }
        Ok(())
    }

    fn install(mut self, app: &mut Studio) {
        let session = &mut app.map;
        self.map.open = session.open;
        self.map.section = session.section;
        self.map.java_keys = session.java_keys;
        self.map.style.budget = session.style.budget;
        self.map.jump = std::mem::take(&mut session.jump);
        self.map.presets = std::mem::take(&mut session.presets);
        self.map.preset_page = session.preset_page;
        self.map.selected_preset = None;
        // Prefer the live editor over the snapshot from when we entered the dimension.
        let script = session.take_script();
        if self.map.overlay.metric == Metric::Script {
            if let Some(source) = script {
                self.map.data = source;
            }
            self.map.active = false;
        } else {
            self.map.parked_script = script;
        }
        app.map = self.map;
        app.display = self.display;
        app.height = self.height;
        app.grid = self.grid;
    }
}

impl Studio {
    // Called only once the new world has been accepted. F5 and layer-only
    // reloads keep whatever the user has changed since the last open.
    pub(crate) fn enter_dimension(&mut self, saved: Result<Option<Box<DimensionView>>>) {
        if self.views.scoped
            && let Some(entry) = self.views.entry.take()
        {
            entry.install(self);
        }
        if self.map.overlay.metric == Metric::Script {
            self.map.active = false;
        }
        self.views = Views {
            entry: Some(Box::new(DimensionView {
                map: self.map.clone(),
                display: self.display,
                height: self.height,
                grid: self.grid,
            })),
            ..Views::default()
        };
        match saved {
            Ok(Some(view)) => {
                view.install(self);
                self.views.saved = true;
                self.views.scoped = true;
            }
            Ok(None) => {}
            Err(e) => {
                self.error = true;
                self.status = format!("{}   ·   {e}", tr("Dimension view"));
            }
        }
    }

    pub(crate) fn dimension_view(&mut self, save: bool) {
        let Some(world) = self.world.as_ref() else {
            return;
        };
        let terrain = world.layers.region.clone();
        if save {
            let defaults = match Defaults::capture(&self.map, self.display, self.height, self.grid)
            {
                Ok(defaults) => defaults,
                Err(err) => {
                    self.view_error(err);
                    return;
                }
            };
            self.start("Dimension view", move || {
                DimensionView::write(&Defaults::save_path()?, &terrain, defaults)?;
                Ok(Update::DimensionView(true))
            });
        } else if self.views.saved {
            self.start("Dimension view", move || {
                DimensionView::forget(&Defaults::save_path()?, &terrain)
                    .map_err(|err| err.context(super::SaveFailure::Database))?;
                Ok(Update::DimensionView(false))
            });
        }
    }

    pub(crate) fn view_saved(&mut self, saved: bool) {
        self.views.scoped = true;
        self.views.saved = saved;
        self.status = if saved {
            "Dimension view saved"
        } else {
            "Dimension view removed"
        }
        .into();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop::{Message, VerticalView, preview::Budget};
    use gpui::{Context, TestAppContext};
    use mca_selector::{overlay::Overlay, world::World};
    use std::sync::Arc;

    fn layer(y: i32) -> Result<Defaults> {
        let mut settings = Settings {
            active: true,
            java_keys: true,
            overlay: Overlay::preset(Metric::Blocks),
            data: "stone".into(),
            ..Default::default()
        };
        settings.style.budget = Budget::MiB256;
        let display = Display {
            view: VerticalView::Layer(y),
            ..Default::default()
        };
        Defaults::capture(&settings, display, y, Grid::both(false))
    }

    #[test]
    fn dimension_views_are_isolated_and_invalid_settings_cannot_load_scripts() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let db = tmp.path().join("settings.sqlite");
        let a = tmp.path().join("世界/region");
        let b = tmp.path().join("世界/DIM-1/region");
        assert!(DimensionView::read(&db, &a)?.is_none() && !db.exists());
        layer(30)?.write(&db)?;
        DimensionView::write(&db, &a, layer(-37)?)?;
        DimensionView::write(&db, &b, layer(43)?)?;
        let mut translucent = layer(16)?;
        translucent.style.color = "#12345680".into();
        DimensionView::write(&db, &a, translucent)?;
        let saved = DimensionView::read(&db, &a)?.unwrap();
        assert_eq!(saved.display.view, VerticalView::Layer(16));
        assert_eq!(saved.map.style.header_color(1., false), Some(0x12345680));
        assert!(saved.map.style.header_color(1., saved.map.active).is_none());
        assert!(saved.map.active && saved.map.data == "stone");
        assert!(!saved.map.java_keys && saved.map.style.budget == Budget::default());
        assert_eq!(DimensionView::read(&db, &b)?.unwrap().height, 43);
        DimensionView::forget(&db, &a)?;
        assert!(DimensionView::read(&db, &a)?.is_none());
        assert_eq!(DimensionView::read(&db, &b)?.unwrap().height, 43);
        assert_eq!(
            super::super::Snapshot::read(&db)?.view()?.unwrap().height,
            30
        );
        let mut bad = layer(42)?;
        bad.metric = Metric::Script.name().to_owned();
        Defaults::store(&db, &key(&a), &serde_json::to_string(&bad)?)?;
        assert!(DimensionView::read(&db, &a).is_err());
        Defaults::store(&db, &key(&a), "{")?;
        assert!(DimensionView::read(&db, &a).is_err());
        assert_eq!(DimensionView::read(&db, &b)?.unwrap().height, 43);
        assert!(!a.exists() && !b.exists());
        Ok(())
    }

    #[gpui::test]
    fn switching_dimensions_restores_session_view_and_preserves_shared_controls(
        cx: &mut TestAppContext,
    ) {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("world");
        std::fs::create_dir_all(path.join("region")).unwrap();
        std::fs::create_dir_all(path.join("DIM-1/region")).unwrap();
        let a = Arc::new(World::open(&path).unwrap());
        let b = Arc::new(World::open_dimension(&path, Some("minecraft:the_nether")).unwrap());
        let db = tmp.path().join("settings.sqlite");
        cx.add_window_view(|window, cx| {
            let mut app = Studio::empty(None, window, cx);
            let deliver = |app: &mut Studio, update, cx: &mut Context<Studio>| {
                app.inbox.push_back(Message::Job(Ok(update)));
                app.poll(cx);
            };
            let open = |world: &Arc<World>| {
                Update::Opened(
                    world.clone(),
                    Ok(vec![]),
                    None,
                    DimensionView::read(&db, &world.layers.region),
                )
            };
            app.map.java_keys = true;
            app.map.jump = "c 10 42".into();
            app.map.style.budget = Budget::MiB128;
            app.map.remember().unwrap();
            app.map.active = false;
            app.display.view = VerticalView::Caves(12);
            app.height = 12;
            deliver(&mut app, open(&a), cx);
            assert!(!app.views.saved);
            DimensionView::write(&db, &a.layers.region, layer(-24).unwrap()).unwrap();
            deliver(&mut app, Update::DimensionView(true), cx);
            assert!(app.views.saved);
            app.height = -24;
            app.display.view = VerticalView::Layer(-24);
            deliver(&mut app, open(&b), cx);
            assert_eq!(app.display.view, VerticalView::Caves(12));
            assert!(!app.views.saved);
            deliver(&mut app, open(&a), cx);
            assert_eq!(app.display.view, VerticalView::Layer(-24));
            assert!(app.views.saved && app.map.active && !app.grid.visible());
            assert_eq!(app.map.data, "stone");
            assert!(app.map.java_keys && app.map.style.budget == Budget::MiB128);
            assert_eq!(app.map.jump, "c 10 42");
            assert_eq!(app.map.presets.len(), 1);
            app.display.view = VerticalView::Layer(-8);
            app.height = -8;
            deliver(&mut app, Update::Reloaded(a.clone(), None), cx);
            assert_eq!(app.height, -8);
            DimensionView::forget(&db, &a.layers.region).unwrap();
            deliver(&mut app, Update::DimensionView(false), cx);
            assert!(!app.views.saved && app.height == -8);
            deliver(&mut app, open(&a), cx);
            assert_eq!(app.display.view, VerticalView::Caves(12));
            assert!(!app.map.active && app.grid.visible());
            Defaults::store(&db, &key(&b.layers.region), "invalid").unwrap();
            deliver(&mut app, open(&b), cx);
            assert!(app.error && Arc::ptr_eq(app.world.as_ref().unwrap(), &b));
            assert_eq!(app.display.view, VerticalView::Caves(12));
            app.map.install(Overlay::preset(Metric::Script), "1".into());
            DimensionView::write(&db, &a.layers.region, layer(-41).unwrap()).unwrap();
            deliver(&mut app, open(&a), cx);
            assert_eq!(app.display.view, VerticalView::Layer(-41));
            assert_eq!(app.map.script_source(), "1");
            app.map.install(Overlay::preset(Metric::Script), "0".into());
            assert_eq!(app.map.data, "1");
            assert!(!app.map.active);
            app.map.data = "x + 99".into();
            app.map.presets = Default::default();
            app.map.java_keys = false;
            app.map.style.budget = Budget::MiB256;
            app.map.jump = "b 50 20".into();
            DimensionView::forget(&db, &b.layers.region).unwrap();
            deliver(&mut app, open(&b), cx);
            assert_eq!(app.map.overlay.metric, Metric::Script);
            assert_eq!(app.map.data, "x + 99");
            assert!(!app.map.active);
            assert!(app.map.presets.is_empty() && !app.map.java_keys);
            assert_eq!(app.map.jump, "b 50 20");
            assert!(app.map.style.budget == Budget::MiB256);
            app
        });
    }
}
