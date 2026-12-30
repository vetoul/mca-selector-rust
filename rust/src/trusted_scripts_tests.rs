use super::*;
use anyhow::{Context as _, Result, ensure};
use mca_selector::{fixture, query::Query};

#[path = "trusted_drafts_tests.rs"]
mod sharing;

const FILTER_PROGRAM: &str = "import net.querz.mcaselector.io.mca.ChunkData
boolean filter(ChunkData c) {
    assert c.selected()
    assert c.location().getZ() == 0
    return c.location().getX() == 1
}";
const SUM_PROGRAM: &str = "import net.querz.mcaselector.io.mca.ChunkData
int get(ChunkData c) { return c.location().getX() - 2 }";
const BOUND_SUM: &str = "import net.querz.mcaselector.io.mca.ChunkData
import javax.script.ScriptContext
def editor = net.querz.mcaselector.config.ConfigProvider.GLOBAL.overlayScript
assert editor.text().startsWith('import net.querz.mcaselector.io.mca.ChunkData')
context.setAttribute('offset', 2, ScriptContext.ENGINE_SCOPE)
get = { ChunkData c -> c.location().getX() - offset }";
const CHANGE_PROGRAM: &str = "import net.querz.mcaselector.io.mca.ChunkData
void apply(ChunkData c) {
    c.region().getData().putLong('InhabitedTime', c.selected() ? 50001L : 50002L)
}";

fn strip() -> Selection {
    let mut selection = Selection::default();
    for x in [0, 1, 2, 8] {
        selection.set(x, 0, true);
    }
    selection
}

#[test]
fn every_language_has_a_trust_warning_and_explicit_commands() {
    for (i, lang) in crate::language::LANGUAGES.iter().enumerate() {
        ui_language::set(i);
        for key in [
            FILTER,
            CHANGE,
            SUM,
            CHOOSE,
            WARNING,
            ONCE,
            MAP,
            START,
            STOP,
            STARTING,
            STOPPED,
            NOTICE,
            drafts::WITH_DRAFTS,
            drafts::EXPLAIN,
            RECENT_PATHS,
            SHARE_PATHS,
            history::CHOOSE_LISTS,
            history::SCRIPT_PATHS,
            history::WORLD_PATHS,
            history::BOTH,
            history::SHARE_WORLDS,
        ] {
            assert_eq!(tr(key) == key, i == 0, "{} {key}", lang.code);
        }
        assert!(tr(WARNING).contains("JAR"), "{}", lang.code);
    }
    ui_language::set(0);
}

#[gpui::test]
fn cancelled_or_stale_trust_prompts_cannot_start_a_job(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Generated");
    fixture::generate(&path, 1, false).unwrap();
    let world = Arc::new(World::open(&path).unwrap());
    let (view, cx) = cx.add_window_view(|win, cx| Studio::empty(None, win, cx));
    let jar = dir.path().join("never-loaded.jar");
    for case in 0..=39 {
        view.update_in(cx, |s, win, cx| {
            s.accept_index(world.clone());
            s.camera.scale = viewport::TERRAIN_SCALE / 2.;
            s.apply(Arc::new(strip()));
            if case == 32 {
                s.map
                    .install(Overlay::preset(Metric::InhabitedTime), String::new());
                s.map.remember().unwrap();
            }
            s.filter.query = format!("Script: {FILTER_PROGRAM}");
            s.tools.fields = format!("Script: {CHANGE_PROGRAM}");
            s.map.overlay = Overlay::preset(Metric::Script);
            s.map.data = SUM_PROGRAM.into();
            let run = match case {
                5 | 6 | 15 | 30 | 34 => Run::Change(ChangeScope::Dimension),
                7 | 8 | 13 | 35 => Run::Sum,
                9..=12 | 16..=20 | 31 | 36 => Run::Map,
                _ => Run::Filter,
            };
            if case >= 29 {
                s.finish_script(
                    run.target(),
                    run.source(s).unwrap().to_owned(),
                    dir.path().join("old.groovy"),
                    Ok(()),
                );
            }
            let request = Request::capture(s, run).unwrap();
            assert!(request.current(s));
            if case >= 29 {
                let file = request
                    .display
                    .desktop
                    .as_ref()
                    .unwrap()
                    .script_file
                    .as_ref()
                    .unwrap();
                assert!(file.saved && file.path.ends_with("old.groovy"));
            }
            request.confirm(jar.clone(), s, win, cx);
            match case {
                0 | 9 => (),
                1 => s.filter.query.push(' '),
                2 => s.filter.radius = "1".into(),
                3 => s.filter.mode = Combine::Add,
                4 => s.filter.within = true,
                5 => s.tools.fields.clear(),
                6 => s.accept_index(Arc::new(World::open(&path).unwrap())),
                7 => s.map.overlay = Overlay::preset(Metric::Timestamp),
                8 => s.apply(Arc::new(Selection::default())),
                10 => s.map.data.push(' '),
                11 => s.map.overlay = Overlay::preset(Metric::DataVersion),
                12..=15 => s.display.altitude = !s.display.altitude,
                16 => s.map.style.smooth = !s.map.style.smooth,
                17 => s.map.style.show_missing = !s.map.style.show_missing,
                18 => s.map.style.marker.size += 1,
                19 => s.map.overlay.smooth = !s.map.overlay.smooth,
                20 => s.map.style.level = 32,
                21 => s.map.style.color = "#123456".into(),
                22 => s.map.style.tints[1] = "#12345678".into(),
                23 => s.processing.active.write = Some(5),
                24 => s.grid.chunks = !s.grid.chunks,
                25 => s.grid.regions = !s.grid.regions,
                26 => s.map.coordinates = s.map.coordinates.next(),
                27 => s.tools.saves_folder = Some(Arc::from(dir.path())),
                28 => s.set_timing(Some(crate::trace::Trace::open(false).unwrap())),
                32 => s.control(Control::Toggle(0)),
                33 => s.tools.fields.push(' '),
                34 => s.map.data.clear(),
                35 => s.filter.query.clear(),
                36 => s.finish_script(
                    ScriptTarget::Change,
                    CHANGE_PROGRAM.into(),
                    dir.path().join("shared.groovy"),
                    Ok(()),
                ),
                37 => s.tools.fields = "InhabitedTime=23".into(),
                38 => s.world_defaults = Some(Settings::default().script_defaults(s.display)),
                39 => s.processing.active.max_loaded_files = Some(8),
                29 | 31 => s.finish_script(
                    run.target(),
                    run.source(s).unwrap().to_owned(),
                    dir.path().join("new.groovy"),
                    Ok(()),
                ),
                30 => s.finish_script(
                    run.target(),
                    "other text".into(),
                    dir.path().join("old.groovy"),
                    Ok(()),
                ),
                _ => unreachable!(),
            }
        });
        cx.simulate_prompt_answer(match case {
            0 | 9 => "Cancel",
            33..=37 => drafts::WITH_DRAFTS,
            10..=12 | 16..=20 | 31 => START,
            _ => ONCE,
        });
        cx.run_until_parked();
        view.read_with(cx, |s, _| {
            assert!(
                !s.busy && s.scan.is_none() && s.writing.is_none() && !s.error,
                "case {case}"
            );
        });
    }

    // Positive control. Confirming the unchanged request must start exactly
    // one scan. Use a missing JAR so this test never launches a runtime.
    // Keep system threads away from GPUI's simulated executor.
    let (tx, rx) = async_channel::unbounded();
    view.update_in(cx, |s, win, cx| {
        s.tx = tx;
        s.apply(Arc::new(strip()));
        let request = Request::capture(s, Run::Filter).unwrap();
        request.confirm(jar, s, win, cx);
        // The normal approval must not depend on unrelated editors.
        s.map.data.push(' ');
    });
    cx.simulate_prompt_answer(ONCE);
    cx.run_until_parked();
    view.read_with(cx, |s, _| {
        assert!(s.busy && s.scan.is_some() && s.writing.is_none());
    });
    let start = std::time::Instant::now();
    loop {
        if let Ok(message) = rx.try_recv() {
            let Message::Job(Err(error)) = message else {
                panic!("missing JAR should fail validation");
            };
            assert!(format!("{error:#}").contains("Expected a trusted MCA Selector jar"));
            break;
        }
        assert!(start.elapsed().as_secs() < 5);
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert!(rx.is_empty());
}

#[gpui::test]
fn a_groovy_total_belongs_to_one_script_selection_and_world(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Generated");
    fixture::generate(&path, 1, false).unwrap();
    let world = Arc::new(World::open(&path).unwrap());
    let (view, cx) = cx.add_window_view(|win, cx| Studio::empty(None, win, cx));
    view.update(cx, |s, _| {
        s.accept_index(world.clone());
        s.apply(Arc::new(strip()));
        s.camera.scale = viewport::TERRAIN_SCALE / 2.;
        let old = s.selected.clone();
        s.map.overlay = Overlay::preset(Metric::Script);
        s.map.data = SUM_PROGRAM.into();
        let stats = Statistics {
            count: 4,
            sum: 3,
            min: -2,
            max: 6,
        };
        let original = s.script_view(ScriptTarget::Overlay);
        s.tools.fields = format!("Script: {CHANGE_PROGRAM}");
        let mut shared = original.clone();
        shared.desktop.as_mut().unwrap().shared =
            s.offer_drafts(ScriptTarget::Overlay, &mut String::new());
        s.accept_trusted_sum(old.clone(), SUM_PROGRAM.into(), shared.clone(), stats);
        assert_eq!(s.trusted_sum(), Some(stats));
        s.tools.fields.push(' ');
        assert_eq!(s.trusted_sum(), None);
        s.accept_trusted_sum(old.clone(), SUM_PROGRAM.into(), shared, stats);
        assert_eq!(s.trusted_sum(), None);
        s.display.view = VerticalView::Caves(-15);
        s.accept_trusted_sum(old.clone(), SUM_PROGRAM.into(), original.clone(), stats);
        assert_eq!(s.trusted_sum(), None);
        s.display = original.terrain;
        s.accept_trusted_sum(old.clone(), SUM_PROGRAM.into(), original.clone(), stats);
        s.display.shading = !s.display.shading;
        assert_eq!(s.trusted_sum(), None);
        s.display = original.terrain;
        assert_eq!(s.trusted_sum(), Some(stats));
        s.world_defaults = Some(Settings::default().script_defaults(s.display));
        assert_eq!(s.trusted_sum(), None);
        s.world_defaults = None;
        assert_eq!(s.trusted_sum(), Some(stats));
        s.tools.saves_folder = Some(Arc::from(world.root.as_path()));
        assert_eq!(s.trusted_sum(), None);
        s.tools.saves_folder = None;
        assert_eq!(s.trusted_sum(), Some(stats));
        let grid = s.grid;
        let coordinates = s.map.coordinates;
        s.grid.chunks = !s.grid.chunks;
        assert_eq!(s.trusted_sum(), None);
        s.grid = grid;
        s.map.coordinates = coordinates.next();
        assert_eq!(s.trusted_sum(), None);
        s.map.coordinates = coordinates;
        assert_eq!(s.trusted_sum(), Some(stats));
        s.map.hidden_groups.toggle("shipwreck");
        assert_eq!(s.trusted_sum(), None);
        s.map.hidden_groups.toggle("shipwreck");
        assert_eq!(s.trusted_sum(), Some(stats));
        let mut other = Settings::default();
        other.remember().unwrap();
        s.map.presets = other.presets;
        assert_eq!(s.trusted_sum(), None);
        s.control(Control::Remove(0));
        assert_eq!(s.trusted_sum(), Some(stats));
        s.map.style.marker.border += 1;
        assert_eq!(s.trusted_sum(), None);
        s.map.style.marker.border -= 1;
        assert_eq!(s.trusted_sum(), Some(stats));
        s.map.data.push(' ');
        assert_eq!(s.trusted_sum(), None);
        s.map.data.pop();
        s.apply(Arc::new(Selection::default()));
        s.accept_trusted_sum(
            old,
            SUM_PROGRAM.into(),
            s.script_view(ScriptTarget::Overlay),
            stats,
        );
        assert_eq!(s.trusted_sum(), None);
        s.apply(Arc::new(strip()));
        s.accept_trusted_sum(
            s.selected.clone(),
            SUM_PROGRAM.into(),
            s.script_view(ScriptTarget::Overlay),
            stats,
        );
        assert_eq!(s.trusted_sum(), Some(stats));
        s.accept_index(world);
        assert_eq!(s.trusted_sum(), None);
    });
}

#[test]
#[ignore = "requires a trusted local MCA Selector 2.9 JAR and Java"]
fn trusted_path_presets_match_the_map() -> Result<()> {
    use fastnbt::nbt;
    use mca_selector::region::{Writer, encode};

    let jar = PathBuf::from(
        std::env::var_os("MCA_SELECTOR_REFERENCE_JAR").context("Specify the trusted 2.9 JAR")?,
    );
    let dir = tempfile::tempdir()?;
    let root = dir.path().join("Generated");
    let mut originals = Vec::new();
    for (layer, data) in [
        (
            "region",
            nbt!({"DataVersion":3465, "xPos":0, "zPos":0,
            "sections":[{"Y":-3i8}], "coords":[I;6,7,8], "key.size":9, "[1]":10}),
        ),
        (
            "poi",
            nbt!({"DataVersion":3465, "Sections":{"0":{"Records":[{"pos":[I;1,17,3]}]}}}),
        ),
        (
            "entities",
            nbt!({"DataVersion":3465, "Position":[I;0,0], "雪":27, "a/b":32}),
        ),
    ] {
        std::fs::create_dir_all(root.join(layer))?;
        let path = root.join(layer).join("r.0.0.mca");
        let mut writer = Writer::create(&path)?;
        writer.push(0, 1, &encode(&fastnbt::to_bytes(&data)?)?)?;
        writer.finish()?;
        originals.push((std::fs::read(&path)?, path));
    }
    let mut map = Settings::default();
    let mut expected = Vec::new();
    for (path, number) in [
        ("region/sections/[0]/Y", -3),
        ("entities/雪", 27),
        ("poi/Sections/0/Records.size", 1),
        ("poi/Sections/0/Records/[0]/pos/[1]", 17),
        ("region/coords/[1]", 7),
        ("region/sections/[7]/Y", 0),
        ("region/sections/0/Y", 0),
        ("region/coords.size", 3),
        (r"region/key\.size", 9),
        (r"region/\[1]", 10),
        (r"entities/a\/b", 32),
    ] {
        map.install(Overlay::preset(Metric::Path), path.into());
        map.remember()?;
        let values = map
            .overlay
            .read(&root, mca_selector::selection::Region(0, 0))?;
        assert_eq!(values[0], number, "{path}");
        expected.push(number);
    }
    let view = ScriptView {
        desktop: Some(map.script_settings(
            Grid {
                chunks: false,
                regions: false,
            },
            "en_GB",
            None,
            2,
            Limits::default(),
            false,
        )),
        terrain: Display::default(),
    };
    let program = r"
        import net.querz.mcaselector.io.mca.ChunkData
        def presets = net.querz.mcaselector.config.ConfigProvider.OVERLAY.getOverlays()
        get = { ChunkData data ->
            def actual = presets.collect { it.parseValue(data) }
            assert actual == EXPECTED
            assert presets[0].multiValues().toList() == ['region', 'sections', '[0]', 'Y']
            assert presets[1].multiValues().toList() == ['entities', '雪']
            assert presets[2].multiValues().toList() == ['poi','Sections','0','Records.size']
            assert presets[10].multiValues().toList() == ['entities', 'a/b']

            // Changing the path must give the same result as installing a
            // native preset, including escaped names and numeric arrays.
            def changing = presets[0]
            def paths = presets.collect { it.getRawMultiValues() }
            def names = presets.collect { it.multiValues().toList() }
            def restored = presets.last()
            def snapshots = presets.collect { preset ->
                def json = new com.google.gson.JsonObject()
                preset.writeCustomJSON(json)
                return json
            }
            presets.eachWithIndex { preset, i ->
                def copy = preset.clone()
                assert !copy.is(preset) && copy.same(preset) && preset.same(copy)
                assert copy == preset
                assert copy.toString() == preset.toString()
                assert copy.getRawMin() == preset.getRawMin()
                assert copy.getRawMax() == preset.getRawMax()
                assert copy.getRawMultiValues() == paths[i]
                assert copy.getMultiValuesID() == preset.getMultiValuesID()
                assert copy.parseValue(data) == actual[i]
                assert copy.clone().parseValue(data) == actual[i]
                copy.multiValues()[0] = 'changed'
                copy.setActive(!preset.isActive())
                assert copy.setMultiValuesString('region/coords/[0]')
                assert copy.parseValue(data) == 6
                assert !copy.equals(preset) && copy.same(preset)
                assert preset.multiValues().toList() == names[i]
                assert preset.parseValue(data) == actual[i]
            }
            snapshots.eachWithIndex { json, i ->
                def before = json.deepCopy()
                restored.readCustomJSON(json)
                restored.readCustomJSON(json)
                assert restored.parseValue(data) == actual[i]
                assert restored.clone().parseValue(data) == actual[i]
                assert restored.multiValues().toList() == names[i]
                assert restored.getRawMultiValues() == paths[i]
                assert json == before
                // Java 2.9's bare path array cannot distinguish a name
                // like '[1]' from an index. Every other path is lossless.
                def bare = json.deepCopy()
                bare.remove('rawMultiValues')
                restored.readCustomJSON(bare)
                assert restored.parseValue(data) == (paths[i] == 'region/\\[1]' ? 0 : actual[i])
            }
            assert !changing.same(restored)
            def edited = snapshots[4].deepCopy()
            edited.getAsJsonArray('path').set(1, new com.google.gson.JsonPrimitive('[2]'))
            restored.readCustomJSON(edited)
            assert restored.getRawMultiValues() == 'region/coords/[2]'
            assert restored.parseValue(data) == 8
            for (def invalid : [null, new com.google.gson.JsonObject(), new com.google.gson.JsonArray(),
                                '', '[2147483648]', 'x' * 65536]) {
                def bad = snapshots[4].deepCopy()
                bad.getAsJsonArray('path').set(1, invalid instanceof String ?
                    new com.google.gson.JsonPrimitive(invalid) : invalid)
                restored.readCustomJSON(snapshots[4])
                assert restored.parseValue(data) == 7
                restored.readCustomJSON(bad)
                assert restored.multiValues().length == 0
                assert restored.parseValue(data) == 0
                assert restored.clone().parseValue(data) == 0
            }
            paths.eachWithIndex { path, i ->
                assert changing.setMultiValuesString(path)
                assert changing.getRawMultiValues() == path
                assert changing.multiValues().toList() == names[i]
                assert changing.parseValue(data) == actual[i]
                def json = new com.google.gson.JsonObject()
                changing.writeCustomJSON(json)
                assert json.getAsJsonArray('path').size() == names[i].size() - 1
            }

            assert changing.setMultiValuesString('region/coords/[01]')
            assert changing.parseValue(data) == 7
            assert changing.setMultiValuesString('region/coords/[2147483647]')
            assert changing.parseValue(data) == 0
            def deep = 'region' + '/x' * 64
            def wide = 'region/x' + '雪' * 21842 + 'xx'
            assert changing.setMultiValuesString(deep)
            assert changing.setMultiValuesString(wide)
            for (def bad : [null, '', 'region', 'other/foo', 'region/', 'region//x',
                            'region/a/', 'region/a\\', 'region/.size', deep + '/x', wide + 'x',
                            'region/coords/[2147483648]', 'region/coords/[999999999999].size']) {
                assert changing.setMultiValuesString('region/coords/[1]')
                assert changing.parseValue(data) == 7
                assert !changing.setMultiValuesString(bad)
                assert changing.multiValues().length == 0
                assert changing.parseValue(data) == 0
            }
            return actual.sum()
        }
    "
    .replace("EXPECTED", &format!("{expected:?}"));
    let mut selected = Selection::default();
    selected.set(0, 0, true);
    let stats = Overlay::trusted_statistics(
        &jar,
        &program,
        &World::open(&root)?,
        &selected,
        view,
        &Default::default(),
    )?;
    assert_eq!(
        stats.sum,
        expected.into_iter().map(i128::from).sum::<i128>()
    );
    for (original, path) in originals {
        assert_eq!(std::fs::read(path)?, original);
    }
    Ok(())
}

#[test]
#[ignore = "requires a trusted local MCA Selector 2.9 JAR and Java"]
fn trusted_desktop_operations_match_the_requested_scope() -> Result<()> {
    let jar = PathBuf::from(
        std::env::var_os("MCA_SELECTOR_REFERENCE_JAR").context("Specify the trusted 2.9 JAR")?,
    );
    let dir = tempfile::tempdir()?;
    let root = dir.path().join("Generated");
    fixture::generate(&root, 1, false)?;
    let region = root.join("region/r.0.0.mca");
    let original = std::fs::read(&region)?;
    for name in [
        "DIM-1",
        "DIM1",
        "DIM-42",
        "DIM7",
        "dimensions/example/雪 山",
        "dimensions/minecraft/overworld",
        "dimensions/minecraft/the_nether",
        "dimensions/minecraft/the_end",
    ] {
        let other = root.join(name).join("region");
        std::fs::create_dir_all(&other)?;
        std::fs::copy(&region, other.join("r.0.0.mca"))?;
    }
    let world = Arc::new(World::open(&root)?);
    let selected = Arc::new(strip());
    let filter = filter_panel::Filter {
        within: true,
        mode: Combine::Subtract,
        radius: "1".into(),
        ..Default::default()
    };
    // Top-level code runs before before(), region gates and chunk callbacks.
    const CHECK_VIEW: &str = "
        def view = net.querz.mcaselector.config.ConfigProvider.WORLD
        def saved = net.querz.mcaselector.config.ConfigProvider.DEFAULT_WORLD
        assert saved != null && !saved.is(view)
        assert saved.worldDirs == null && saved.regionDir == null
        assert saved.worldUUID == null && saved.dimensionDirectories == null
        assert saved.cacheDir == null && saved.cacheDBDir == null
        assert saved.renderHeight == 91 && saved.renderCaves && !saved.renderLayerOnly
        assert saved.shade && !saved.shadeWater && saved.shadeAltitude
        assert !saved.smoothRendering && saved.smoothOverlays && saved.showNonexistentRegions
        assert saved.structureIconSize == 37 && saved.structureIconBorderSize == 2
        assert saved.renderHeaderOnlyZoomLevel == 4
        assert saved.tileMapBackground == 'PURPLE_CHECKERBOARD'
        saved.setRenderHeight(111)
        def dimensions = view.getDimensionDirectories()
        assert dimensions*.name == ['overworld', 'the_nether', 'the_end', '雪 山',
                                     'Generated', 'DIM-1', 'DIM1', 'DIM-42', 'DIM7']
        assert dimensions[4] == view.worldDirs.region.parentFile
        assert dimensions.every { it instanceof File && it.isDirectory() }
        assert view.renderHeight == -30
        assert view.renderLayerOnly && !view.renderCaves
        assert !view.shade && view.shadeWater && !view.shadeAltitude
        assert view.smoothRendering && !view.smoothOverlays && !view.showNonexistentRegions
        assert view.structureIconSize == 41 && view.structureIconBorderSize == 3
        assert view.renderHeaderOnlyZoomLevel == 64
        assert view.tileMapBackground == 'BLUE_CHECKERBOARD'
        def global = net.querz.mcaselector.config.ConfigProvider.GLOBAL
        assert global.processThreads == 6 && global.writeThreads == 3
        assert global.maxLoadedFiles == 7
        assert global.getDebug()
        assert global.getRecentWorlds().isEmpty()
        assert global.getRecentFilterScripts().isEmpty()
        assert global.getRecentChangeScripts().isEmpty()
        assert global.getRecentOverlayScripts().isEmpty()
        def editors = [global.filterScript, global.changeScript, global.overlayScript]
        def active = editors.findAll { !it.text().isEmpty() }
        assert active.size() == 1
        def draft = active.first()
        int slot = editors.indexOf(draft)
        assert draft.text().startsWith('import net.querz.mcaselector.io.mca.ChunkData')
        assert draft.text().endsWith(['// filter 雪', '// change 雪', '// overlay 雪'][slot])
        assert draft.saved() == (slot == 0)
        if (slot == 1) assert draft.file() == null
        else assert draft.file() == new File(dimensions[4].parentFile, '雪 山 $script.groovy')
        assert editors.findAll { it != draft }.every { it.file() == null && !it.saved() }
        assert global.getMcSavesDir() == new File(dimensions[4].parentFile, '雪 山 $saves').path
        def icons = global.getStructureIcons()
        assert icons.size() == 26
        assert icons.getBoolean('minecraft:village_taiga')
        assert icons.containsKey('minecraft:shipwreck')
        assert !icons.getBoolean('minecraft:shipwreck')
        assert !icons.containsKey('minecraft:shipwreck_beached')
        assert !global.showChunkGrid() && global.showRegionGrid()
        assert global.showCoordinates() && global.getCoordinateStyle() == 'EDGE'
        assert saved.zoomLevelLODColor.toInt() == (int)0x80123456L
        assert view.zoomLevelLODColor.toInt() == 0x00010203
        assert global.chunkSelectionColor.toInt() == 0x04112233
        assert global.regionSelectionColor.toInt() == 0x55010203
        assert global.pasteChunksColor.toInt() == (int)0x88112233L
        assert global.chunkSelectionColor.toString() == '0x11223304'
        assert global.chunkSelectionColor.setAlphaPercent(0.5d).toInt() == (int)0x80112233L
        if (ModuleLayer.boot().findModule('javafx.graphics').isPresent()) {
            assert global.pasteChunksColor.makeJavaFXColor().toString() == '0x11223388'
        }
        assert global.locale.toString() == 'fr_FR'
        def presets = net.querz.mcaselector.config.ConfigProvider.OVERLAY.getOverlays()
        assert presets != null
        assert presets.collect { it.type.toString() } == [
            'InhabitedTime', 'LastUpdate', 'Timestamp', 'DataVersion', '#Entities',
            '#TileEntities', 'AverageHeight', '#Blocks', 'Path', 'Path'
        ]
        assert presets[0].isActive() && !presets[1].isActive()
        assert presets[0].min() == 0 && presets[0].max() == 12000
        assert presets[0].getMinHue() == 0.6666667f
        assert presets[0].getMaxHue() == 0.0f
        assert presets[6].min() == -64 && presets[6].rawMax == '320'
        assert presets[7].rawMultiValues == 'stone,example:ore,dirt'
        assert presets[7].multiValues().toList() == ['minecraft:stone','example:ore','minecraft:dirt']
        assert presets[8].rawMultiValues == 'region/sections.size'
        assert presets[8].multiValues().toList() == ['region', 'sections.size']
        assert presets[9].rawMultiValues == 'entities/雪'
        assert presets[9].rawMin == '-2147483648' && presets[9].min() == Integer.MIN_VALUE
        assert presets[9].rawMax == '4294967296' && presets[9].max() == null
        assert !presets[9].isValid()
        assert presets[9].minHue == 0.125f && presets[9].maxHue == 0.75f
        presets.clear()
    ";
    let style = map_style::Style {
        smooth: true,
        show_missing: false,
        level: 0,
        color: "#01020300".into(),
        background: viewport::Backdrop::Blue,
        tints: ["#11223304".into(), "#01020355".into(), "#11223388".into()],
        marker: markers::MarkerStyle {
            size: 41,
            border: 3,
        },
        ..Default::default()
    };
    let mut map = Settings {
        style,
        coordinates: coordinates::Coordinates::Edge,
        ..Settings::default()
    };
    for metric in Metric::ALL {
        if metric == Metric::Script {
            continue;
        }
        let data = if metric == Metric::Blocks {
            "stone,example:ore,dirt"
        } else {
            metric.default_data().unwrap_or_default()
        };
        map.install(Overlay::preset(metric), data.into());
        map.remember()?;
    }
    map.presets.toggle(1);
    map.install(
        Overlay::parse(
            Metric::Path,
            "-2147483648",
            "4294967296",
            Some((0.125, 0.75)),
        )?,
        "entities/雪".into(),
    );
    map.remember()?;
    map.hidden_groups.toggle("shipwreck");
    map.overlay.smooth = false;
    let grid = Grid {
        chunks: false,
        regions: true,
    };
    // A disconnected folder is still a saved preference. Transmit it verbatim
    // without resolving, creating or probing it during script startup.
    let saves = dir.path().join("雪 山 $saves");
    let mut view = ScriptView {
        desktop: Some(map.script_settings(
            grid,
            "fr_FR",
            Some(Arc::from(saves.as_path())),
            6,
            Limits {
                process: None,
                write: Some(3),
                max_loaded_files: Some(7),
            },
            true,
        )),
        terrain: Display {
            view: VerticalView::Layer(-30),
            shading: false,
            water: true,
            altitude: false,
        },
    };
    let mut defaults = Settings::default();
    defaults.style.level = 4;
    defaults.style.marker = markers::MarkerStyle {
        size: 37,
        border: 2,
    };
    defaults.style.background = viewport::Backdrop::Purple;
    defaults.style.color = "#12345680".into();
    defaults.overlay.smooth = true;
    view.desktop.as_mut().unwrap().defaults = Some(defaults.script_defaults(Display {
        view: VerticalView::Caves(91),
        water: false,
        ..Display::default()
    }));
    // Simulate a file replaced after opening. Its contents must never
    // override the text approved in the prompt.
    let file = dir.path().join("雪 山 $script.groovy");
    std::fs::write(&file, "throw new AssertionError('source reopened')")?;
    view.desktop.as_mut().unwrap().script_file = Some(mca_selector::groovy::ScriptFile {
        path: file.into(),
        saved: true,
    });
    let program = format!("{FILTER_PROGRAM}\n{CHECK_VIEW}\n// filter 雪");
    let left = filter.trusted_select(
        &world,
        &selected,
        &Default::default(),
        Script {
            jar: &jar,
            source: &program,
            config: ScriptConfig::View(view.clone()),
        },
    )?;
    let mut expected = Selection::default();
    expected.set(8, 0, true);
    assert_eq!(left, expected);
    view.desktop
        .as_mut()
        .unwrap()
        .script_file
        .as_mut()
        .unwrap()
        .saved = false;
    let program = format!("{BOUND_SUM}\n{CHECK_VIEW}\n// overlay 雪");
    let stats = Overlay::trusted_statistics(
        &jar,
        &program,
        &world,
        &selected,
        view.clone(),
        &Default::default(),
    )?;
    assert_eq!(
        stats,
        Statistics {
            count: 4,
            sum: 3,
            min: -2,
            max: 6
        }
    );
    view.desktop.as_mut().unwrap().script_file = None;
    for (scope, value, count) in [
        (ChangeScope::Selected, 50001, 4),
        (ChangeScope::Dimension, 50002, 1024),
    ] {
        let output = dir.path().join(scope.label());
        let job = jobs::OutputJob {
            writers: 2,
            progress: Arc::default(),
        };
        let program = if matches!(scope, ChangeScope::Dimension) {
            use mca_selector::groovy::{OpenScripts, ScriptDraft, ScriptFile};
            let shared = OpenScripts {
                filter: Some(ScriptDraft {
                    text: "throw new AssertionError('inert draft')".into(),
                    file: Some(ScriptFile {
                        path: dir.path().join("雪 山 $script.groovy").into(),
                        saved: false,
                    }),
                }),
                overlay: Some(ScriptDraft {
                    text: "  // 絵\nnot a program".into(),
                    file: None,
                }),
                change: None,
            };
            view.desktop.as_mut().unwrap().shared = Some(Arc::new(shared));
            format!(
                r#"{CHANGE_PROGRAM}
                def g = net.querz.mcaselector.config.ConfigProvider.GLOBAL
                assert g.filterScript.file().name == '雪 山 $script.groovy'
                assert !g.filterScript.saved()
                assert g.filterScript.text() == "throw new AssertionError('inert draft')"
                assert g.overlayScript.file() == null && !g.overlayScript.saved()
                assert g.overlayScript.text() == '  // 絵\nnot a program'
                assert g.changeScript.text().endsWith('// active')
                // active"#
            )
        } else {
            format!("{CHANGE_PROGRAM}\n{CHECK_VIEW}\n// change 雪")
        };
        let update = change(
            &job,
            &world,
            selected.clone(),
            scope,
            Script {
                jar: &jar,
                source: &program,
                config: ScriptConfig::View(view.clone()),
            },
            &output,
        )?;
        ensure!(matches!(update, Update::Done(_)));
        let copy = World::open(&output)?;
        let changed = Query::parse(&format!("InhabitedTime = {value}"))?.run(&copy, None)?;
        assert_eq!(copy.count_selected(&changed), count);
        if matches!(scope, ChangeScope::Selected) {
            assert_eq!(changed, *selected);
            assert!(
                Query::parse("InhabitedTime = 579")?
                    .run(&copy, None)?
                    .contains(3, 0)
            );
        }
        assert_eq!(std::fs::read(&region)?, original);
    }
    assert!(!saves.exists());
    Ok(())
}

#[cfg(windows)]
#[test]
#[ignore = "requires Windows and a GPU to read back the compact script actions"]
fn compact_trusted_scripts_in_every_language() -> Result<()> {
    compact_layout::compact_async("MCA_SELECTOR_GROOVY_FRAMES", async |cx, handle, output| {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("Generated");
        fixture::generate(&path, 1, false)?;
        let world = Arc::new(World::open(&path)?);
        for (index, lang) in crate::language::LANGUAGES.iter().enumerate() {
            for (name, run, panel) in [
                ("filter", Run::Filter, ScrollPanel::Selection),
                (
                    "change",
                    Run::Change(ChangeScope::Selected),
                    ScrollPanel::Tools,
                ),
                ("sum", Run::Sum, ScrollPanel::View),
            ] {
                cx.update_window(handle, |root, win, cx| -> Result<()> {
                    let studio = root.downcast::<Studio>().unwrap();
                    studio.update(cx, |s, cx| {
                        ui_language::set(index);
                        s.accept_index(world.clone());
                        s.camera.scale = viewport::TERRAIN_SCALE / 2.;
                        s.apply(Arc::new(strip()));
                        s.tools_open = run.target() == ScriptTarget::Change;
                        s.map.open = run.target() == ScriptTarget::Overlay;
                        s.map.section = map_controls::Section::Overlay;
                        s.map.overlay = Overlay::preset(Metric::Script);
                        s.map.data = SUM_PROGRAM.into();
                        s.accept_trusted_sum(
                            s.selected.clone(),
                            SUM_PROGRAM.into(),
                            s.script_view(ScriptTarget::Overlay),
                            Statistics {
                                count: 4,
                                sum: 3,
                                min: -2,
                                max: 6,
                            },
                        );
                        s.filter.options = true;
                        s.filter.query = format!("Script: {FILTER_PROGRAM}");
                        s.tools.fields = format!("Script: {CHANGE_PROGRAM}");
                        s.panel_scroll(panel).set_offset(Default::default());
                        s.scripts.recent = Some((run.target(), Vec::new()));
                        s.scripts.reveal.set(true);
                        cx.notify();
                    });
                    win.draw(cx).clear(cx);
                    win.draw(cx).clear(cx);
                    let s = studio.read(cx);
                    let scroll = s.panel_scroll(panel);
                    ensure!(
                        !s.scripts.reveal.get() && scroll.max_offset().x <= px(1.),
                        "{} {name} script controls",
                        lang.code
                    );
                    ensure!(Request::capture(s, run).is_some_and(|request| request.current(s)));
                    let frame = win.render_to_image()?;
                    ensure!(frame.width() >= 880 && frame.height() >= 680);
                    if let Some(dir) = &output {
                        frame.save(dir.join(format!("{}-{name}.png", lang.code)))?;
                    }
                    Ok(())
                })??;
            }
        }
        Ok(())
    })
}

// This hidden window uses the real worker, GPUI scene, shader, tile jobs
// and status values. Only the reviewed scripts below are ever launched.
#[cfg(windows)]
#[test]
#[ignore = "requires a trusted MCA Selector 2.9 JAR, Windows, Java and GPU"]
fn live_groovy_map_on_a_real_gpui_window() -> Result<()> {
    use map_controls::{Control, Section};
    use std::time::{Duration, Instant};
    let jar = PathBuf::from(
        std::env::var_os("MCA_SELECTOR_REFERENCE_JAR").context("Specify the trusted 2.9 JAR")?,
    );
    async fn wait(cx: &mut AsyncApp, handle: AnyWindowHandle, fail: bool) -> Result<()> {
        let start = Instant::now();
        loop {
            cx.background_executor()
                .timer(Duration::from_millis(25))
                .await;
            if cx.update_window(handle, |root, win, cx| -> Result<bool> {
                win.draw(cx).clear(cx);
                let studio = root.downcast::<Studio>().unwrap();
                let s = studio.read(cx);
                ensure!(
                    start.elapsed() < Duration::from_secs(60),
                    "Map timed out with {} batches and {} pending tiles. Status was {}",
                    s.batches,
                    s.pending.len(),
                    s.status
                );
                ensure!(fail || !s.error, "Unexpected desktop error: {}", s.status);
                if s.busy || !s.pending.is_empty() || s.batches != 0 {
                    return Ok(false);
                }
                if fail {
                    return Ok(s.error && s.scripts.map_session.is_none() && !s.map.active);
                }
                Ok(s.scripts.map_session.is_some() && s.map.active && s.ready_tiles == 1)
            })?? {
                return Ok(());
            }
        }
    }

    compact_layout::compact_async(
        "MCA_SELECTOR_LIVE_FRAMES",
        async move |cx, handle, output| {
            let dir = tempfile::tempdir()?;
            let folder = dir.path().join("Generated terrain");
            let dimensions = folder.join("dimensions");
            let nether = dimensions.join("minecraft/the_nether");
            fixture::generate(&folder, 1, true)?;
            std::fs::create_dir_all(&nether)?;
            std::fs::rename(folder.join("region"), nether.join("region"))?;
            for name in ["minecraft/overworld", "minecraft/the_end", "example/island"] {
                let other = dimensions.join(name).join("region");
                std::fs::create_dir_all(&other)?;
                std::fs::copy(nether.join("region/r.0.0.mca"), other.join("r.0.0.mca"))?;
            }
            let world = Arc::new(World::open_dimension(
                &folder,
                Some("minecraft:the_nether"),
            )?);
            let file = world.layers.region.join("r.0.0.mca");
            let original = std::fs::read(&file)?;
            for scenario in [
                "stop",
                "edit",
                "reload",
                "view",
                "style",
                "grid",
                "coordinates",
                "hidden coordinates",
                "saves",
                "timing",
                "script path",
                "shared draft",
                "preset",
                "failure",
            ] {
                let fail = scenario == "failure";
                cx.update_window(handle, |root, win, cx| {
                    let studio = root.downcast::<Studio>().unwrap();
                    studio.update(cx, |s, cx| {
                        ui_language::set(0);
                        s.accept_index(world.clone());
                        s.apply(Arc::new(strip()));
                        s.camera.x = 16.;
                        s.camera.z = 16.;
                        s.camera.scale = 12.;
                        s.map.open = true;
                        s.map.section = Section::Overlay;
                        s.map.presets = Default::default();
                        if scenario == "preset" {
                            s.map.install(Overlay::preset(Metric::AverageHeight), String::new());
                            s.map.remember().unwrap();
                        }
                        s.map.overlay = Overlay::preset(Metric::Script);
                        s.map.active = false;
                        s.tools.saves_folder = (scenario == "saves").then(|| Arc::from(folder.as_path()));
                        s.map.data = if scenario == "timing" {
                            s.set_timing(Some(crate::trace::Trace::open(false).unwrap()));
                            format!("{SUM_PROGRAM}\nassert net.querz.mcaselector.config.ConfigProvider.GLOBAL.getDebug()")
                        } else if scenario == "saves" {
                            format!("{SUM_PROGRAM}\ndef g = net.querz.mcaselector.config.ConfigProvider.GLOBAL\nassert new File(g.mcSavesDir).name == 'Generated terrain'")
                        } else if scenario == "script path" {
                            BOUND_SUM.into()
                        } else if scenario == "style" {
                            s.map.style.show_missing = false;
                            SUM_PROGRAM.replace(
                                "return c.location()",
                                "assert !net.querz.mcaselector.config.ConfigProvider.WORLD.showNonexistentRegions; return c.location()",
                            )
                        } else if scenario == "grid" {
                            s.grid = Grid { chunks: true, regions: false };
                            format!("{SUM_PROGRAM}\ndef g = net.querz.mcaselector.config.ConfigProvider.GLOBAL\nassert g.showChunkGrid() && !g.showRegionGrid()")
                        } else if scenario == "coordinates" {
                            s.map.coordinates = coordinates::Coordinates::Off;
                            format!("{SUM_PROGRAM}\ndef g = net.querz.mcaselector.config.ConfigProvider.GLOBAL\nassert !g.showCoordinates() && g.getCoordinateStyle() == 'DYNAMIC'")
                        } else if scenario == "hidden coordinates" {
                            s.map.coordinates = coordinates::Coordinates::Grid;
                            s.map.coordinates_hidden = true;
                            format!("{SUM_PROGRAM}\ndef g = net.querz.mcaselector.config.ConfigProvider.GLOBAL\nassert !g.showCoordinates() && g.getCoordinateStyle() == 'GRID'")
                        } else if scenario == "view" {
                            s.display.view = VerticalView::Below(62);
                            SUM_PROGRAM.replace(
                                "return c.location()",
                                "assert net.querz.mcaselector.config.ConfigProvider.WORLD.renderHeight == 62; return c.location()",
                            )
                        } else if fail {
                            SUM_PROGRAM.replace(
                                "return c.location().getX() - 2",
                                "throw new IllegalStateException('deliberate map failure')",
                            )
                        } else {
                            SUM_PROGRAM.into()
                        };
                        s.map.data.push_str("
                            def view = net.querz.mcaselector.config.ConfigProvider.WORLD
                            def directories = view.dimensionDirectories
                            assert directories*.name == ['overworld', 'the_nether', 'the_end', 'island']
                            assert directories[1] == view.worldDirs.region.parentFile
                        ");
                        if scenario == "preset" {
                            s.map.data.push_str("
                                def presets = net.querz.mcaselector.config.ConfigProvider.OVERLAY.overlays
                                assert presets.size() == 1 && presets[0].isActive() && presets[0].min() == -64
                            ");
                        } else if scenario == "stop" {
                            s.map.data.push_str("\nassert net.querz.mcaselector.config.ConfigProvider.OVERLAY.overlays == null");
                        }
                        if scenario == "script path" {
                            s.map.data.push_str("
                                def g = net.querz.mcaselector.config.ConfigProvider.GLOBAL
                                assert g.overlayScript.file().name == '絵.groovy'
                                assert g.overlayScript.saved()
                                assert g.filterScript.text().empty
                            ");
                            s.finish_script(ScriptTarget::Overlay, s.map.data.clone(), dir.path().join("絵.groovy"), Ok(()));
                        }
                        s.map.low = "-2".into();
                        s.map.high = "29".into();
                        if scenario == "shared draft" {
                            s.filter.query = "Script:   filter draft 雪".into();
                            s.tools.fields = "Script: throw new Exception()".into();
                            s.map.data.push_str("
                                def g = net.querz.mcaselector.config.ConfigProvider.GLOBAL
                                assert g.filterScript.text() == '  filter draft 雪'
                                assert g.changeScript.text() == 'throw new Exception()'
                                assert g.overlayScript.text().startsWith('import ')
                            ");
                        }
                        let mut request = Request::capture(s, Run::Map).unwrap();
                        if scenario == "shared draft" {
                            request.display.desktop.as_mut().unwrap().shared =
                                s.offer_drafts(ScriptTarget::Overlay, &mut String::new());
                        }
                        assert!(request.current(s));
                        request.start(jar.clone(), s);
                        assert!(s.busy && s.scan.is_some());
                        cx.notify();
                    });
                    win.draw(cx).clear(cx);
                })?;
                wait(cx, handle, fail).await?;
                if fail {
                    cx.update_window(handle, |root, _, cx| {
                        let studio = root.downcast::<Studio>().unwrap();
                        let s = studio.read(cx);
                        assert!(s.status.contains("deliberate map failure"), "{}", s.status);
                    })?;
                    continue;
                }
                let first = cx.update_window(handle, |root, win, cx| {
                    let studio = root.downcast::<Studio>().unwrap();
                    studio.update(cx, |s, cx| {
                        s.hover = Some(MapHover::at((8, 0), (8.5, 0.5)));
                        assert_eq!(s.overlay_sample(false), Some(6));
                        let before = s.map.current().unwrap();
                        s.map.high = "12".into();
                        s.act(Action::Map(Control::Apply), win, cx);
                        s.act(Action::Map(Control::Smooth), win, cx);
                        let edited = s.map.current().unwrap();
                        assert!(s.scripts.map_session.as_ref().unwrap().owns(&edited));
                        assert!(edited.smooth && edited.high == 12);
                        s.act(Action::Sum, win, cx);
                        before
                    })
                })?;
                wait(cx, handle, false).await?;
                cx.update_window(handle, |root, win, cx| -> Result<()> {
                    let studio = root.downcast::<Studio>().unwrap();
                    win.draw(cx).clear(cx);
                    let s = studio.read(cx);
                    ensure!(
                        s.statistics
                            .as_ref()
                            .is_some_and(|(_, stats)| stats.sum == 3 && stats.count == 4)
                    );
                    ensure!(s.overlay_sample(false) == Some(6));
                    if scenario == "stop"
                        && let Some(path) = &output
                    {
                        let scroll = s.panel_scroll(ScrollPanel::View);
                        scroll.set_offset(point(px(0.), -scroll.max_offset().y));
                        win.draw(cx).clear(cx);
                        win.render_to_image()?.save(path.join("live.png"))?;
                    }
                    studio.update(cx, |s, cx| match scenario {
                        "stop" => s.act(Action::Heat(false), win, cx),
                        "preset" => {
                            s.act(Action::Map(Control::Page(1)), win, cx);
                            assert!(s.scripts.map_session.is_some());
                            s.act(Action::Map(Control::Toggle(0)), win, cx);
                        }
                        "edit" => {
                            s.map.data.push(' ');
                            cx.notify();
                        }
                        "shared draft" => {
                            s.filter.query.push(' ');
                            cx.notify();
                        }
                        "script path" => {
                            // Same text and saved flag, different file association.
                            s.finish_script(
                                ScriptTarget::Overlay,
                                s.map.data.clone(),
                                dir.path().join("other.groovy"),
                                Ok(()),
                            );
                            cx.notify();
                        }
                        "reload" => s.accept_index(world.clone()),
                        "view" => s.act(Action::View(VerticalView::Surface), win, cx),
                        "style" => s.act(Action::Map(Control::Missing), win, cx),
                        "grid" => s.act(Action::RegionGrid, win, cx),
                        "coordinates" => s.act(Action::Map(Control::Coordinates), win, cx),
                        "hidden coordinates" => {
                            s.act(Action::Map(Control::ToggleCoordinates), win, cx)
                        }
                        "timing" => {
                            s.set_timing(None);
                            cx.notify();
                        }
                        "saves" => {
                            s.tools.saves_folder = None;
                            cx.notify();
                        }
                        _ => unreachable!(),
                    });
                    win.draw(cx).clear(cx);
                    let s = studio.read(cx);
                    ensure!(
                        !s.map.active && s.scripts.map_session.is_none() && s.statistics.is_none()
                    );
                    Ok(())
                })??;
                ensure!(
                    first.read(&world.root, Region(0, 0)).is_err(),
                    "reader survived {scenario}"
                );
                assert_eq!(std::fs::read(&file)?, original);
                println!("Live map {scenario} released the binding and preserved the original");
            }
            Ok(())
        },
    )
}
