use anyhow::Result;
use fastnbt::nbt;
use mca_selector::{
    overlay::{Metric, Overlay},
    region::{Writer, encode},
    selection::Region,
    tiles::{Display, Tiles},
    world::{Overrides, World},
};
use std::{fs, path::Path, process::Command};

const FILE: &str = "r.0.0.mca";

fn setup(path: &Path) -> Result<()> {
    fs::create_dir_all(path.join("base"))?;
    fs::create_dir_all(path.join("empty/region"))?;
    fs::write(path.join("base/level.dat"), b"retained metadata")?;
    for (name, data) in [
        (
            "terrain",
            nbt!({"DataVersion":3465,"xPos":0,"zPos":0,"yPos":-4,"Status":"minecraft:full",
            "InhabitedTime":245i64,"sections":[{"Y":3i8,"block_states":{"palette":[{"Name":"minecraft:stone"}]},
            "biomes":{"palette":["minecraft:plains"]}}]}),
        ),
        (
            "places",
            nbt!({"DataVersion":3465,"Sections":{},"count":375}),
        ),
        (
            "mobs",
            nbt!({"DataVersion":3465,"Entities":[{"id":"minecraft:pig"}],"Position":[I;0,0]}),
        ),
    ] {
        let dir = path.join(name);
        fs::create_dir(&dir)?;
        let mut w = Writer::create(&dir.join(FILE))?;
        w.push(0, 812, &encode(&fastnbt::to_bytes(&data)?)?)?;
        w.finish()?;
        fs::write(dir.join("meta"), name)?;
    }
    fs::write(path.join("selection.csv"), "0;0;0;0\n")?;
    Ok(())
}

fn run(path: &Path, mode: &str, args: &[&str], success: bool) -> Result<()> {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_mca-selector"));
    cmd.current_dir(path).env("LOCALAPPDATA", path).args([
        "--mode",
        mode,
        "--process-threads",
        "1",
    ]);
    if mode == "import" {
        cmd.args([
            "--world",
            "empty",
            "--source-world",
            "base",
            "--source-region",
            "terrain",
            "--source-poi",
            "places",
            "--source-entities",
            "mobs",
        ]);
    } else {
        cmd.args([
            "--world",
            "base",
            "--region",
            "terrain",
            "--poi",
            "places",
            "--entities",
            "mobs",
        ]);
    }
    let result = cmd.args(args).output()?;
    assert_eq!(
        result.status.success(),
        success,
        "{cmd:?} {}",
        String::from_utf8_lossy(&result.stderr)
    );
    Ok(())
}

#[test]
fn split_inputs_reach_the_cli_queries_images_and_all_output_layers() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path();
    setup(path)?;
    run(
        path,
        "select",
        &[
            "--query",
            r#"Script: region.getLong("InhabitedTime") == 245 && poi.getInt("count") == 375 && entities.getList("Entities").size() == 1"#,
            "--output",
            "picked.csv",
        ],
        true,
    )?;
    assert_eq!(fs::read_to_string(path.join("picked.csv"))?, "0;0;0;0\n");
    run(
        path,
        "image",
        &["--input", "picked.csv", "-o", "map.png"],
        true,
    )?;
    let map = image::open(path.join("map.png"))?.to_rgba8();
    assert_eq!(map.dimensions(), (16, 16));
    assert!(map.pixels().all(|pixel| pixel[3] == 255));
    run(
        path,
        "export",
        &[
            "-s",
            "picked.csv",
            "-o",
            "export",
            "--output-region",
            "export/custom/terrain",
            "--output-entities",
            "separate entities",
            "--output-poi",
            "separate POI",
        ],
        true,
    )?;
    run(path, "import", &["-o", "combined"], true)?;
    run(path, "compact", &["-o", "compact"], true)?;
    for (source, layer, output) in [
        ("terrain", "region", "export/custom/terrain"),
        ("places", "poi", "separate POI"),
        ("mobs", "entities", "separate entities"),
    ] {
        let original = fs::read(path.join(source).join(FILE))?;
        for dest in [
            path.join(output),
            path.join("compact").join(layer),
            path.join("combined").join(layer),
        ] {
            assert_eq!(fs::read(dest.join(FILE))?, original, "{}", dest.display());
        }
        assert_eq!(
            fs::read_to_string(path.join("compact").join(layer).join("meta"))?,
            source
        );
    }
    assert_eq!(
        fs::read(path.join("compact/level.dat"))?,
        b"retained metadata"
    );
    assert!(!path.join("export/region").exists());
    Ok(())
}

#[test]
fn external_layers_are_used_for_measured_overlays_and_isolated_cache_entries() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path();
    setup(path)?;
    let open = |terrain: &str| {
        World::open_layers(
            &path.join("base"),
            None,
            Overrides {
                region: Some(&path.join(terrain)),
                poi: Some(&path.join("places")),
                entities: Some(&path.join("mobs")),
            },
        )
    };
    let db = path.join("tiles.sqlite");
    let world = open("terrain")?;
    let mut cache = Tiles::open_world(&world, &db, Display::default())?;
    for (overlay, expected) in [
        (Overlay::preset(Metric::Entities), 1),
        (Overlay::preset(Metric::Path).with_data("poi/count")?, 375),
        (
            Overlay::preset(Metric::Script)
                .with_data(r#"entities.getList("Entities").size()+poi.getInt("count")"#)?,
            376,
        ),
    ] {
        let tile = cache.render_at(Region(0, 0), Some(overlay), 4)?;
        assert_eq!(tile.values.unwrap()[0], expected);
    }
    let picked = mca_selector::selection::Selection::load(&path.join("selection.csv"))?;
    let other = open("empty/region")?;
    assert_eq!(
        Tiles::open_world(&other, &db, Display::default())?.clear(&picked)?,
        0
    );
    assert_eq!(cache.clear(&picked)?, 1);
    Ok(())
}

#[test]
fn conflicting_outputs_and_late_read_failure_publish_nothing() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path();
    setup(path)?;
    let original = fs::read(path.join("terrain").join(FILE))?;
    for (region, poi) in [
        ("shared", "shared"),
        ("new/data", "new/data/inside"),
        ("places/new", "extra"),
        ("external", "mobs"),
        ("new", "extra"),
    ] {
        run(
            path,
            "export",
            &[
                "-s",
                "selection.csv",
                "-o",
                "new",
                "--output-region",
                region,
                "--output-poi",
                poi,
            ],
            false,
        )?;
        assert!(!path.join("new").exists());
        assert!(!path.join("external").exists());
        assert!(!path.join("shared").exists());
    }
    fs::write(path.join("mobs").join(FILE), b"malformed")?;
    run(
        path,
        "export",
        &[
            "-s",
            "selection.csv",
            "-o",
            "new",
            "--output-region",
            "external",
            "--output-poi",
            "extra",
        ],
        false,
    )?;
    for name in ["new", "external", "extra"] {
        assert!(!path.join(name).exists());
    }
    assert_eq!(fs::read(path.join("terrain").join(FILE))?, original);
    assert!(fs::read_dir(path)?.all(|e| {
        !e.unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".mca-stage-")
    }));
    Ok(())
}

#[test]
fn split_inputs_cannot_consume_a_world_or_another_dimension() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path();
    setup(path)?;
    let base = path.join("base");
    let nether = base.join("DIM-1");
    fs::create_dir_all(nether.join("region"))?;
    fs::create_dir_all(nether.join("poi"))?;
    fs::create_dir_all(base.join("custom/places"))?;
    fs::create_dir_all(base.join("DIM-42/region"))?;
    fs::create_dir_all(base.join("DIM-42/poi"))?;
    let check = |poi: &Path| {
        World::open_layers(
            &base,
            Some("overworld"),
            Overrides {
                region: Some(&path.join("terrain")),
                poi: Some(poi),
                entities: Some(&path.join("mobs")),
            },
        )
    };
    for poi in [
        path,
        &base,
        &nether,
        &nether.join("poi"),
        &base.join("DIM-42"),
        &base.join("DIM-42/poi"),
        &path.join("terrain"),
        &path.join("mobs"),
    ] {
        assert!(check(poi).is_err(), "{}", poi.display());
    }
    let chosen = base.join("custom/places");
    fs::copy(path.join("places").join(FILE), chosen.join(FILE))?;
    let world = check(&chosen)?;
    fs::write(nether.join("note"), "other dimension")?;
    let out = path.join("copy");
    mca_selector::operations::apply(
        &world,
        &Default::default(),
        mca_selector::operations::Edit::Compact,
        &out,
    )?;
    assert_eq!(
        fs::read(out.join("poi").join(FILE))?,
        fs::read(chosen.join(FILE))?
    );
    assert_eq!(
        fs::read_to_string(out.join("DIM-1/note"))?,
        "other dimension"
    );
    assert!(!out.join("custom/places").exists());
    Ok(())
}
