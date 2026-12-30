//! Desktop query state and its cancellable background job. Selection history
//! receives a single completed mask, never a partially processed batch.
use super::*;
use mca_selector::query::{FilterIndex, Progress, Query};

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Purpose {
    Select,
    Grow,
    Export,
    Trim,
}

#[derive(Clone)]
pub(super) struct Filter {
    pub index: Arc<FilterIndex>,
    pub query: String,
    pub radius: String,
    pub within: bool,
    pub mode: Combine,
    pub options: bool,
}
impl Default for Filter {
    fn default() -> Self {
        Self {
            index: Arc::new(FilterIndex::with_coordinate_cache()),
            query: "InhabitedTime < 1200".into(),
            radius: "0".into(),
            within: false,
            mode: Combine::Replace,
            options: false,
        }
    }
}
impl Filter {
    fn execute(
        &self,
        world: &Arc<World>,
        selection: &Selection,
        progress: &Progress,
        purpose: Purpose,
    ) -> anyhow::Result<Selection> {
        self.execute_with(world, selection, progress, purpose, None)
    }

    pub(super) fn trusted_select(
        &self,
        world: &Arc<World>,
        selection: &Selection,
        progress: &Progress,
        script: mca_selector::groovy::Script<'_>,
    ) -> anyhow::Result<Selection> {
        self.execute_with(world, selection, progress, Purpose::Select, Some(script))
    }

    fn execute_with(
        &self,
        world: &Arc<World>,
        selection: &Selection,
        progress: &Progress,
        purpose: Purpose,
        groovy: Option<mca_selector::groovy::Script<'_>>,
    ) -> anyhow::Result<Selection> {
        let expand_only = purpose == Purpose::Grow;
        let radius = self
            .radius
            .trim()
            .parse::<i32>()
            .ok()
            .filter(|r| (0..=128).contains(r))
            .ok_or_else(|| anyhow::anyhow!("Enter a radius between 0 and 128 chunks"))?;
        let limit = (self.within && !expand_only).then_some(selection);
        if limit.is_some() || expand_only {
            // Standalone filters can inspect sidecars or vacant coordinates.
            // Output operations still require generated terrain.
            let script_selection = purpose == Purpose::Select
                && (groovy.is_some() || ScriptTarget::Filter.body(&self.query).is_some());
            let has_input = if script_selection {
                !selection.is_empty()
            } else {
                world.count_selected(selection) > 0
            };
            anyhow::ensure!(has_input, "Select chunks on the map first");
        }
        let mut matches = if expand_only {
            anyhow::ensure!(
                radius > 0,
                "Enter a radius above zero to grow the selection"
            );
            world.selected(selection)
        } else if let Some(script) = groovy {
            mca_selector::groovy::filter_script(script, world, limit, progress)?
        } else {
            let query = Query::parse_for_world(&self.query, world, Some(progress))?;
            if purpose == Purpose::Select {
                self.index.select(&query, world, limit, progress)?
            } else {
                query.run_with_progress(world, limit, progress)?
            }
        };
        if radius != 0 {
            matches = matches
                .expand_into_while(radius, Some(&world.regions), || !progress.cancelled())?;
            if let Some(mask) = limit {
                matches =
                    mask.combine_while(matches, Combine::Intersect, || !progress.cancelled())?;
            }
        }
        // Output actions operate on the matches alone. Adding or subtracting
        // the user's map selection here could trim unrelated chunks.
        match purpose {
            Purpose::Select => {
                selection.combine_while(matches, self.mode, || !progress.cancelled())
            }
            Purpose::Grow => Ok(matches),
            Purpose::Export | Purpose::Trim => {
                anyhow::ensure!(
                    world.count_selected(&matches) > 0,
                    "No chunks matched the filter"
                );
                Ok(matches)
            }
        }
    }
}
impl Studio {
    fn filter_progress(&mut self, world: &Arc<World>, purpose: Purpose) -> Progress {
        // Output jobs ignore the combine mode and must never preview an edit scope.
        if purpose == Purpose::Select
            && let Ok(radius @ 0..=128) = self.filter.radius.trim().parse::<i32>()
            && self.camera.scale >= viewport::TERRAIN_SCALE
        {
            let visible = self.visible.get(self.camera, world);
            if visible.len() <= viewport::MAX_TERRAIN {
                let tx = self.tx.clone();
                return Progress::with_radius_preview(
                    self.filter.mode,
                    visible.iter().map(|&(r, _)| r),
                    radius,
                )
                .on_first_preview(move || {
                    let _ = tx.try_send(Message::PreviewReady);
                });
            }
        }
        Progress::default()
    }

    pub(super) fn run_filter(&mut self, purpose: Purpose) {
        if self.busy {
            return;
        }
        let Some(world) = self.world.clone() else {
            return;
        };
        let filter = self.filter.clone();
        let trace = self.timing.as_ref().map(|t| t.trace());
        let selection = self.selected.clone();
        let progress = self.filter_progress(&world, purpose);
        self.start_scan_with(
            if purpose == Purpose::Grow {
                ScanKind::Grow
            } else {
                ScanKind::Filter
            },
            progress,
            move |progress| {
                let start = std::time::Instant::now();
                let found = filter.execute(&world, &selection, progress, purpose)?;
                if purpose == Purpose::Select
                    && let Some(trace) = trace
                {
                    trace.event(format_args!(
                        "desktop_filter elapsed_ms={:.2} indexed={} column_bytes={} verified_coordinate_regions={}",
                        start.elapsed().as_secs_f64() * 1000.,
                        progress.used_index(),
                        filter.index.bytes(),
                        progress.verified_regions()
                    ));
                }
                Ok(match purpose {
                    Purpose::Export => Update::FilteredOutput(Command::ExportMatches, found),
                    Purpose::Trim => Update::FilteredOutput(Command::TrimMatches, found),
                    Purpose::Grow | Purpose::Select => Update::Selection(selection, found),
                })
            },
        );
    }
    pub(super) fn adjust_structures(&mut self, rule: StructureRule) {
        if self.busy {
            return;
        }
        let Some(world) = self.world.clone() else {
            return;
        };
        if self.count == 0 {
            self.error = true;
            self.status = "Select chunks on the map first".into();
            return;
        }
        let seed = self.selected.clone();
        self.start_scan(ScanKind::Structures, move |progress| {
            let found = rule.apply(&world, (*seed).clone(), progress)?;
            Ok(Update::Selection(seed, found))
        });
    }
    pub(super) fn filter_controls(&self, cx: &mut Context<Self>) -> Div {
        let options = self.filter.options;
        let changed = self.filter.within || self.filter.radius != "0";
        let heading = row()
            .flex_wrap()
            .child(label("CHUNK FILTER"))
            .child(div().flex_1());
        let heading = if self.editing_script(Field::Query).is_some() {
            heading.child(script_files::newline_hint())
        } else {
            heading.child(button(
                cx,
                "Edit rules",
                Action::Rules(rule_builder::Edit::Open),
                false,
            ))
        };
        let mut panel = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(heading)
            .child(self.entry(cx, Field::Query))
            .child(
                row()
                    .child(div().flex_1().child(button(
                        cx,
                        "Run filter",
                        Action::Filter(Purpose::Select),
                        false,
                    )))
                    .child(button(
                        cx,
                        "Options",
                        Action::FilterOptions,
                        options || changed,
                    )),
            );
        if options {
            panel = panel
                .child(
                    row()
                        .child(label("RADIUS IN CHUNKS"))
                        .child(div().flex_1())
                        .child(div().w(px(64.)).child(self.entry(cx, Field::Radius))),
                )
                .child(setting(
                    cx,
                    "Search inside selection",
                    Action::Within,
                    self.filter.within,
                ))
                .child(button(
                    cx,
                    "Export matches",
                    Action::Filter(Purpose::Export),
                    false,
                ))
                .child(button(
                    cx,
                    "Save copy without matches",
                    Action::Filter(Purpose::Trim),
                    false,
                ))
                .child(button(
                    cx,
                    "Grow current selection",
                    Action::Filter(Purpose::Grow),
                    false,
                ))
                .child(button(
                    cx,
                    "Include linked structures",
                    Action::Structures(StructureRule::Include(Coverage::References)),
                    false,
                ))
                .child(button(
                    cx,
                    "Include structure pieces",
                    Action::Structures(StructureRule::Include(Coverage::ReferencesAndPieces)),
                    false,
                ))
                .child(button(
                    cx,
                    "Deselect partial structures",
                    Action::Structures(StructureRule::ExcludePartial),
                    false,
                ))
                .child(self.script_controls(cx, ScriptTarget::Filter));
        } else if changed {
            panel = panel.child(
                div()
                    .text_size(px(12.))
                    .text_color(rgb(ACCENT))
                    .truncate()
                    .child(format!(
                        "{}   ·   {} {}",
                        tr(if self.filter.within {
                            "Selection only"
                        } else {
                            "Whole dimension"
                        }),
                        tr("Radius"),
                        self.filter.radius
                    )),
            );
        }
        self.reveal_input(
            panel,
            Field::Query,
            self.panel_scroll(ScrollPanel::Selection),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{Combine, Filter, Progress, Purpose, Query, Selection, World};
    use anyhow::Result;
    use mca_selector::fixture;
    use std::sync::Arc;
    #[gpui::test]
    fn provisional_highlights_never_change_history_or_edit_scope(cx: &mut gpui::TestAppContext) {
        use super::{Message, Scan, ScanKind, Studio, Update};
        use mca_selector::query::FilterIndex;

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sample");
        fixture::generate(&path, 1, false).unwrap();
        let world = Arc::new(World::open(&path).unwrap());
        let (view, cx) = cx.add_window_view(|win, cx| Studio::empty(None, win, cx));
        view.update(cx, |s, cx| {
            s.accept_index(world.clone());
            s.camera.fit(&world);
            s.filter.index = Arc::new(FilterIndex::default());
            s.filter.query = "InhabitedTime >= 0".into();
            let mut initial = Selection::default();
            initial.set(0, 0, true);
            s.apply(Arc::new(initial));
            let original = s.selected.clone();
            // This test drives the inbox synchronously. The deterministic
            // GPUI executor cannot be woken from a Rayon thread. Capture
            // the real signal and deliver it on the test thread instead.
            let (tx, signals) = async_channel::unbounded();
            let live_tx = std::mem::replace(&mut s.tx, tx);
            for (purpose, radius) in [
                (Purpose::Grow, "0"),
                (Purpose::Export, "0"),
                (Purpose::Trim, "0"),
                (Purpose::Grow, "1"),
                (Purpose::Export, "1"),
                (Purpose::Trim, "128"),
            ] {
                s.filter.radius = radius.into();
                let progress = s.filter_progress(&world, purpose);
                s.filter
                    .execute(&world, &original, &progress, Purpose::Select)
                    .unwrap();
                assert!(
                    progress
                        .preview_mask(super::Region(0, 0), Default::default())
                        .is_none()
                );
                assert!(signals.is_empty());
                s.filter.index.clear();
            }

            for (radius, outcome) in [
                ("0", "cancel"),
                ("1", "cancel"),
                ("128", "error"),
                ("1", "edit"),
                ("128", "accept"),
            ] {
                s.filter.radius = radius.into();
                s.filter.index.clear();
                let progress = Arc::new(s.filter_progress(&world, Purpose::Select));
                let matches = s
                    .filter
                    .execute(&world, &original, &progress, Purpose::Select)
                    .unwrap();
                s.busy = true;
                s.scan = Some(Scan {
                    kind: ScanKind::Filter,
                    progress: progress.clone(),
                });
                let wake = signals.try_recv().expect("first preview must wake the UI");
                assert!(matches!(wake, Message::PreviewReady));
                assert!(signals.is_empty());
                s.inbox.push_back(wake);
                s.poll(cx);
                assert!(s.busy && s.scan.is_some());
                let tiles = s.preview_tiles(true).0;
                assert_eq!(tiles.len(), 1);
                assert!(tiles[0].provisional);
                assert_eq!(tiles[0].selected, matches.mask(tiles[0].region));
                assert!(Arc::ptr_eq(&s.selected, &original));
                assert_eq!(s.count, 1);
                assert!(s.undo.is_empty());
                if outcome == "cancel" {
                    progress.cancel();
                    let tiles = s.preview_tiles(true).0;
                    assert!(!tiles[0].provisional);
                    assert_eq!(tiles[0].selected, original.mask(tiles[0].region));
                } else if outcome == "edit" {
                    let mut new = Selection::default();
                    new.set(1, 1, true);
                    s.change(new);
                    assert!(progress.cancelled());
                }
                s.inbox.push_back(Message::Job(if outcome == "error" {
                    Err(anyhow::anyhow!("Region changed during search"))
                } else {
                    Ok(Update::Selection(original.clone(), matches))
                }));
                s.poll(cx);
                assert!(s.scan.is_none() && !s.busy);
                let tiles = s.preview_tiles(true).0;
                assert!(!tiles[0].provisional);
                assert_eq!(tiles[0].selected, s.selected.mask(tiles[0].region));
                match outcome {
                    "edit" => {
                        assert!(s.selected.contains(1, 1));
                        assert_eq!(s.undo.len(), 1);
                        let mut undo = s.undo.pop_back().unwrap();
                        s.swap_selection(&mut undo);
                        assert!(Arc::ptr_eq(&s.selected, &original));
                    }
                    "accept" => {
                        assert_eq!(s.count, world.count);
                        assert_eq!(s.undo.len(), 1);
                    }
                    _ => {
                        assert!(Arc::ptr_eq(&s.selected, &original));
                        assert!(s.undo.is_empty());
                    }
                }
            }
            s.tx = live_tx;
        });
    }

    fn sparse_selection() -> Result<(tempfile::TempDir, Arc<World>, Selection)> {
        use mca_selector::region::{Writer, encode};
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().join("sparse");
        fixture::generate(&root, 1, false)?;
        for layer in ["poi", "entities"] {
            let dir = root.join(layer);
            std::fs::create_dir_all(&dir)?;
            let mut file = Writer::create(&dir.join("r.-1.0.mca"))?;
            let tag = fastnbt::nbt!({"DataVersion":3465, "score":3});
            file.push(1, 0, &encode(&fastnbt::to_bytes(&tag)?)?)?;
            file.push(2, 0, &encode(b"unselected invalid record")?)?;
            file.finish()?;
        }
        let world = Arc::new(World::open(&root)?);
        let mut selected = Selection::default();
        selected.set(-31, 0, true);
        assert_eq!(world.count_selected(&selected), 0);
        Ok((tmp, world, selected))
    }

    #[test]
    fn native_filter_checks_only_the_requested_sidecar_slots() -> Result<()> {
        let (_tmp, world, selected) = sparse_selection()?;
        let mut filter = Filter {
            within: true,
            query: "Script: data.region() == null && data.entities() != null && data.poi() != null"
                .into(),
            ..Default::default()
        };
        let run = |filter: &Filter, purpose| {
            filter.execute(&world, &selected, &Progress::default(), purpose)
        };
        assert_eq!(run(&filter, Purpose::Select)?, selected);
        for purpose in [Purpose::Grow, Purpose::Export, Purpose::Trim] {
            let error = run(&filter, purpose).unwrap_err();
            assert!(error.to_string().contains("Select chunks on the map first"));
        }
        filter.within = false;
        assert!(run(&filter, Purpose::Select).is_err());
        Ok(())
    }

    #[test]
    #[ignore = "requires a trusted local MCA Selector 2.9 jar and Java"]
    fn filter_within_a_sidecar_selection_preserves_terrain_guards() -> Result<()> {
        use mca_selector::groovy::{Script, ScriptConfig};
        let (_tmp, world, selected) = sparse_selection()?;
        let filter = Filter {
            within: true,
            ..Default::default()
        };
        let jar = std::path::PathBuf::from(std::env::var_os("MCA_SELECTOR_REFERENCE_JAR").unwrap());
        let script = Script {
            jar: &jar,
            config: ScriptConfig::Defaults,
            source: r#"
boolean matchesRegion(int x, int z) {
    assert x == -1 && z == 0
    return true
}
boolean filter(data) {
    assert data.selected() && data.region() == null
    return data.entities() != null && data.poi() != null
}
"#,
        };
        let progress = Progress::default();
        assert_eq!(
            filter.trusted_select(&world, &selected, &progress, script)?,
            selected
        );
        assert_eq!((progress.completed(), progress.total_regions()), (1, 1));
        for purpose in [Purpose::Grow, Purpose::Export, Purpose::Trim] {
            let err = filter
                .execute(&world, &selected, &Progress::default(), purpose)
                .unwrap_err();
            assert!(err.to_string().contains("Select chunks on the map first"));
        }
        Ok(())
    }

    #[test]
    fn scope_survives_radius_and_cancellation() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let path = tmp.path().join("region-test");
        fixture::generate(&path, 2, false)?;
        let w = Arc::new(World::open(&path)?);
        let mut limit = Selection::default();
        limit.set(-1, 0, true);
        limit.set(0, 0, true);
        let mut f = Filter {
            query: "xPos = 0 AND zPos = 0".into(),
            radius: "1".into(),
            within: true,
            mode: Combine::Replace,
            options: true,
            index: Arc::default(),
        };
        let track = Progress::default();
        assert_eq!(f.execute(&w, &limit, &track, Purpose::Select)?, limit);
        assert_eq!(track.completed(), w.regions.len());
        let expanded = f.execute(&w, &limit, &Progress::default(), Purpose::Grow)?;
        assert_eq!(w.count_selected(&expanded), 8);
        f.within = false;
        assert_eq!(
            w.count_selected(&f.execute(&w, &limit, &Progress::default(), Purpose::Select)?),
            5
        );
        let mut inverted = Selection {
            inverted: true,
            ..Default::default()
        };
        inverted.set(0, 0, false);
        assert_eq!(
            w.count_selected(&f.execute(&w, &inverted, &Progress::default(), Purpose::Grow)?),
            w.count
        );
        f.mode = Combine::Subtract;
        f.radius = "0".into();
        let removed = f.execute(&w, &limit, &Progress::default(), Purpose::Select)?;
        assert!(removed.contains(-1, 0) && !removed.contains(0, 0));
        f.mode = Combine::Add;
        assert_eq!(
            f.execute(&w, &removed, &Progress::default(), Purpose::Select)?,
            limit
        );
        f.mode = Combine::Intersect;
        let common = f.execute(&w, &limit, &Progress::default(), Purpose::Select)?;
        assert!(common.contains(0, 0) && !common.contains(-1, 0));
        assert_eq!(w.count_selected(&common), 1);
        f.radius = "129".into();
        assert!(
            f.execute(&w, &limit, &Progress::default(), Purpose::Select)
                .is_err()
        );
        track.cancel();
        assert!(
            Query::parse(&f.query)?
                .run_with_progress(&w, None, &track)
                .is_err()
        );
        assert!(limit.expand_while(16, || !track.cancelled()).is_err());
        Ok(())
    }

    #[test]
    fn only_interactive_selections_reuse_the_range_index() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let path = tmp.path().join("source");
        fixture::generate(&path, 2, false)?;
        let world = Arc::new(World::open(&path)?);
        let mut filter = Filter::default();
        let mut selection = Selection::default();
        let first = Progress::default();
        filter.execute(&world, &selection, &first, Purpose::Select)?;
        assert!(!first.used_index() && filter.index.bytes() > 0);

        filter.within = true;
        filter.radius = "1".into();
        for x in -2..=3 {
            selection.set(x, 0, true);
        }
        // Two hits (ticks 0 and 193), their immediate neighbours and
        // no expanded coordinates outside the user's original scope.
        let mut expected = Selection::default();
        for x in -1..=2 {
            expected.set(x, 0, true);
        }
        for query in [
            "InhabitedTime >= 0 AND InhabitedTime < 200",
            "Rectangle contains 0;0;1;0 AND InhabitedTime >= 0",
            "InhabitedTime < 200 AND Circle contains 0;0;2",
        ] {
            filter.query = query.into();
            for purpose in [Purpose::Select, Purpose::Export, Purpose::Trim] {
                let p = Progress::default();
                assert_eq!(filter.execute(&world, &selection, &p, purpose)?, expected);
                assert_eq!(p.used_index(), purpose == Purpose::Select);
            }
        }
        Ok(())
    }

    #[test]
    fn invalid_exclusions_stop_before_any_desktop_scan_or_cached_result() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let path = tmp.path().join("source");
        fixture::generate(&path, 1, false)?;
        let world = Arc::new(World::open(&path)?);
        let mut filter = Filter {
            query: "Status = full".into(),
            ..Filter::default()
        };
        let mut map = Selection::default();
        map.set(5, 5, true);
        let before = map.clone();
        filter.execute(&world, &map, &Progress::default(), Purpose::Select)?;
        let bytes = filter.index.bytes();
        assert!(bytes > 0);
        for query in [
            "Status != )",
            "Status != ful",
            "Palette !contains (",
            "Palette !contains minecraft:stoen",
            "Biome !contains plians",
            "!(Entities contains piig)",
            "LightPopulated != 2",
            "#TileEntities != -1",
            "Compression != ZLIB_EXT_EXT",
            "Status != AND",
        ] {
            filter.query = query.into();
            for purpose in [Purpose::Select, Purpose::Export, Purpose::Trim] {
                let progress = Progress::default();
                assert!(filter.execute(&world, &map, &progress, purpose).is_err());
                assert_eq!(progress.total_regions(), 0);
                assert!(!progress.used_index());
                assert_eq!(filter.index.bytes(), bytes);
                assert_eq!(map, before);
            }
        }
        Ok(())
    }

    #[test]
    fn direct_outputs_use_the_matches_and_preserve_the_map() -> Result<()> {
        use mca_selector::operations::{self, Edit};
        let tmp = tempfile::tempdir()?;
        let source = tmp.path().join("source");
        fixture::generate(&source, 2, false)?;
        let w = Arc::new(World::open(&source)?);
        let mut map = Selection::default();
        map.set(-1, 0, true);
        map.set(5, 5, true);
        let before = map.clone();
        let mut filter = Filter {
            query: "xPos = 0 AND zPos = 0".into(),
            mode: Combine::Subtract,
            ..Filter::default()
        };
        let progress = Progress::default();
        let export = filter.execute(&w, &map, &progress, Purpose::Export)?;
        assert_eq!(w.count_selected(&export), 1);
        assert!(export.contains(0, 0));
        filter.mode = Combine::Intersect;
        assert_eq!(
            filter.execute(&w, &map, &Progress::default(), Purpose::Export)?,
            export
        );
        let out = tmp.path().join("export");
        operations::apply(&w, &export, Edit::Export, &out)?;
        assert_eq!(World::open(&out)?.count, 1);
        filter.mode = Combine::Add;
        filter.within = true;
        assert!(
            filter
                .execute(&w, &map, &Progress::default(), Purpose::Trim)
                .is_err()
        );
        filter.radius = "1".into();
        filter.within = false;
        let trim = filter.execute(&w, &map, &Progress::default(), Purpose::Trim)?;
        assert_eq!(w.count_selected(&trim), 5);
        assert!(!trim.contains(5, 5));
        let copy = tmp.path().join("trim");
        operations::apply(&w, &trim, Edit::Delete, &copy)?;
        let copy = World::open(&copy)?;
        assert_eq!(copy.count, w.count - 5);
        assert_eq!(copy.count_selected(&map), 1);
        assert_eq!(copy.count_selected(&trim), 0);
        assert_eq!(map, before);
        assert_eq!(World::open(&source)?.count, w.count);
        let cancel = Progress::default();
        cancel.cancel();
        assert!(filter.execute(&w, &map, &cancel, Purpose::Export).is_err());
        Ok(())
    }
}
