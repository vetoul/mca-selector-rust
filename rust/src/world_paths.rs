//! Choose each Anvil layer independently. Only a different terrain source
//! resets the map view, selection and undo stack.
use super::*;
use crate::input_paths::InputPaths;
use mca_selector::query::Progress;
use std::path::Path;

#[derive(Clone, Copy)]
pub(super) enum Layer {
    Terrain,
    Poi,
    Entities,
}

impl Layer {
    fn name(self) -> &'static str {
        match self {
            Self::Terrain => "Region",
            Self::Poi => "POI",
            Self::Entities => "Entities",
        }
    }
    fn dir(self, world: &World) -> &Path {
        match self {
            Self::Terrain => &world.layers.region,
            Self::Poi => &world.layers.poi,
            Self::Entities => &world.layers.entities,
        }
    }
    fn field(self, paths: &mut InputPaths) -> &mut Option<PathBuf> {
        match self {
            Self::Terrain => &mut paths.region,
            Self::Poi => &mut paths.poi,
            Self::Entities => &mut paths.entities,
        }
    }
}

fn open(
    world: &World,
    layer: Layer,
    dir: Option<PathBuf>,
    progress: &Progress,
) -> anyhow::Result<World> {
    let mut inputs = InputPaths::current(world);
    *layer.field(&mut inputs) = dir;
    World::reopen_layers(
        &world.base,
        world.stored_dimension(),
        Some(&world.root),
        inputs.paths(),
        progress,
    )
}

fn updated(
    world: &World,
    next: Arc<World>,
    history: anyhow::Result<Vec<crate::recent::Recent>>,
) -> Update {
    if next.layers.region == world.layers.region {
        Update::Reloaded(next, Some(history))
    } else {
        crate::jobs::opened(next, history, None)
    }
}

impl Studio {
    pub(super) fn change_saves_folder(&mut self, reset: bool) {
        let current = self.tools.saves_folder.clone();
        let title = tr("Saves folder");
        self.start(title, move || {
            let folder = if reset {
                None
            } else {
                let Some(path) = jobs::world_dialog(current.as_deref())
                    .set_title(title)
                    .pick_folder()
                else {
                    return Ok(Update::Cancelled);
                };
                Some(path)
            };
            preferences::Defaults::set_saves_folder(folder.as_deref())?;
            Ok(Update::SavesFolder(folder))
        });
    }

    pub(super) fn saves_panel(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let custom = self.tools.saves_folder.as_deref();
        let welcome = self.world.is_none();
        let mut panel = div()
            .id("saves-folder")
            .flex()
            .flex_col()
            .gap_1()
            .when(welcome, |d| d.items_center())
            .child(
                row()
                    .flex_wrap()
                    .child(button(
                        cx,
                        "Saves folder",
                        Action::SavesFolder(false),
                        false,
                    ))
                    .when(custom.is_none(), |d| d.child(label("Auto")))
                    .when(custom.is_some(), |d| {
                        d.child(button(cx, "Reset", Action::SavesFolder(true), false))
                    }),
            );
        if let Some(path) = custom {
            panel = panel.child(
                div()
                    .truncate()
                    .text_ellipsis_middle()
                    .text_size(px(11.))
                    .text_color(rgb(MUTED))
                    .when(welcome, |d| d.max_w(px(350.)))
                    .child(dunce::simplified(path).to_string_lossy().into_owned()),
            );
        }
        panel
    }

    pub(super) fn change_path(&mut self, layer: Layer, reset: bool) {
        let Some(world) = self.world.clone() else {
            return;
        };
        if world.is_terrain_only() {
            return;
        }
        let title = format!("{} · {}", tr("Paths"), tr(layer.name()));
        self.start_scan(ScanKind::OPEN, move |progress| {
            let path = if reset {
                None
            } else {
                let current = layer.dir(&world);
                let start = if current.is_dir() {
                    current
                } else {
                    &world.root
                };
                let Some(path) = rfd::FileDialog::new()
                    .set_title(&title)
                    .set_directory(start)
                    .pick_folder()
                else {
                    return Ok(Update::Cancelled);
                };
                Some(path)
            };
            let next = Arc::new(open(&world, layer, path, progress)?);
            anyhow::ensure!(progress.commit(), "World load cancelled");
            let history = crate::recent::record(&next);
            Ok(updated(&world, next, history))
        });
    }

    pub(super) fn paths_panel(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let Some(world) = &self.world else {
            return div();
        };
        if world.is_terrain_only() {
            return div()
                .flex()
                .flex_col()
                .gap_2()
                .child(label("Terrain"))
                .child(
                    div().text_color(rgb(MUTED)).text_size(px(12.)).child(
                        dunce::simplified(&world.base)
                            .to_string_lossy()
                            .into_owned(),
                    ),
                );
        }
        let mut paths = InputPaths::current(world);
        let mut panel = div()
            .id("layer-paths")
            .flex()
            .flex_col()
            .gap_2()
            .child(label("Paths"))
            .child(div().text_color(rgb(MUTED)).text_size(px(12.)).child(tr(
                "Choose a folder for each layer. Changing terrain clears the selection.",
            )));
        for layer in [Layer::Terrain, Layer::Poi, Layer::Entities] {
            let path = layer.dir(world).to_string_lossy();
            let text = path.strip_prefix(r"\\?\").unwrap_or(&path).to_owned();
            let custom = layer.field(&mut paths).is_some();
            panel = panel.child(
                div()
                    .id(layer.name())
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        row()
                            .child(button(
                                cx,
                                layer.name(),
                                Action::Map(Control::Path(layer, false)),
                                custom,
                            ))
                            .when(custom, |row| {
                                row.child(button(
                                    cx,
                                    "Reset",
                                    Action::Map(Control::Path(layer, true)),
                                    false,
                                ))
                            }),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_ellipsis_middle()
                            .text_size(px(11.))
                            .text_color(rgb(MUTED))
                            .child(text),
                    ),
            );
        }
        div().child(panel)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mca_selector::fixture;
    use std::fs;

    #[gpui::test]
    fn only_terrain_replacement_clears_selection_and_history(cx: &mut gpui::TestAppContext) {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().join("world");
        fixture::generate(&base, 1, false).unwrap();
        let poi = tmp.path().join("other POI");
        let terrain = tmp.path().join("other region");
        fs::create_dir(&poi).unwrap();
        fs::create_dir(&terrain).unwrap();
        let original = Arc::new(World::open(&base).unwrap());
        let with_poi =
            Arc::new(open(&original, Layer::Poi, Some(poi), &Progress::default()).unwrap());
        let new_map = Arc::new(
            open(
                &with_poi,
                Layer::Terrain,
                Some(terrain),
                &Progress::default(),
            )
            .unwrap(),
        );
        cx.add_window_view(|window, cx| {
            let mut app = Studio::empty(None, window, cx);
            app.world = Some(original.clone());
            let mut selected = Selection::default();
            selected.set(3, 2, true);
            app.change(selected.clone());
            let mut deliver = |app: &mut Studio, previous: &World, world: Arc<World>| {
                let update = updated(previous, world, Ok(vec![]));
                app.inbox.push_back(Message::Job(Ok(update)));
                app.poll(cx);
            };
            deliver(&mut app, &original, with_poi.clone());
            assert_eq!(*app.selected, selected);
            assert_eq!((app.count, app.undo.len()), (1, 1));
            deliver(&mut app, &with_poi, new_map);
            assert_eq!(*app.selected, Selection::default());
            assert_eq!((app.count, app.undo.len()), (0, 0));
            app
        });
    }

    #[test]
    fn changing_a_layer_stays_in_the_open_folder_after_a_layout_change() -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        let base = temp.path().join("save");
        let modern = base.join("dimensions/minecraft/overworld");
        std::fs::create_dir_all(modern.parent().unwrap())?;
        fixture::generate(&modern, 1, false)?;
        let world = World::open(&base)?;
        let poi = temp.path().join("custom points");
        fs::create_dir(&poi)?;
        fs::create_dir(base.join("region"))?;
        let selected = open(&world, Layer::Poi, Some(poi.clone()), &Progress::default())?;
        assert_eq!(selected.root, world.root);
        assert_eq!(selected.layers.region, world.layers.region);
        assert_eq!(selected.layers.poi, poi.canonicalize()?);
        fs::rename(modern.join("region"), modern.join("retired"))?;
        assert!(open(&selected, Layer::Poi, None, &Progress::default()).is_err());
        Ok(())
    }

    #[test]
    fn replacing_and_resetting_layers_is_independent_per_dimension() -> anyhow::Result<()> {
        let tmp = tempfile::tempdir()?;
        let base = tmp.path().join("world");
        let alternate = tmp.path().join("alternate");
        fixture::generate(&base, 1, false)?;
        fixture::generate(&base.join("DIM-1"), 1, false)?;
        fixture::generate(&alternate, 2, false)?;
        let poi = tmp.path().join("points");
        fs::create_dir(&poi)?;
        let original = World::open_dimension(&base, Some("the_nether"))?;
        let edited = open(
            &original,
            Layer::Poi,
            Some(poi.clone()),
            &Progress::default(),
        )?;
        assert_eq!(edited.layers.region, original.layers.region);
        let split = open(
            &edited,
            Layer::Terrain,
            Some(alternate.join("region")),
            &Progress::default(),
        )?;
        assert_eq!(split.root, original.root);
        assert_eq!(split.count, 4096);
        assert_eq!(split.layers.poi, poi.canonicalize()?);
        let reset = open(&split, Layer::Terrain, None, &Progress::default())?;
        assert_eq!(reset.count, 1024);
        assert_eq!(reset.layers, edited.layers);
        assert_eq!(
            open(&reset, Layer::Poi, None, &Progress::default())?.layers,
            original.layers
        );
        fs::remove_dir(poi)?;
        assert!(
            open(
                &edited,
                Layer::Entities,
                Some(tmp.path().join("alternate")),
                &Progress::default()
            )
            .is_err()
        );
        assert_eq!(
            open(&edited, Layer::Poi, None, &Progress::default())?.layers,
            original.layers
        );
        Ok(())
    }
}
