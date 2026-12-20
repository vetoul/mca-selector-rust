use anyhow::{Context, Result};
use gpui::RenderImage;
use mca_selector::{
    fixture,
    gpu::Heat,
    operations::{self, Edit},
    query::Query,
    region::Reader,
    selection::{Region, Selection},
    tiles::{self, Tiles},
    world::World,
};
use serde::Deserialize;
use std::{
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
};

pub enum Update {
    Opened(Arc<World>),
    Selection(Selection),
    Done(String),
    Cancelled,
}
pub enum Message {
    Job(Result<Update>),
    Tile(u64, Region, Result<Arc<RenderImage>>),
}

pub fn open(path: PathBuf) -> Result<Update> {
    Ok(Update::Opened(Arc::new(World::open(&path)?)))
}

pub fn demo() -> Result<Update> {
    let path = tiles::cache_path()?.with_file_name("Windward Isles");
    if !path.try_exists()? {
        let stage = tempfile::tempdir_in(path.parent().unwrap())?;
        let temp = stage.path().join("demo");
        fixture::generate(&temp, 4, true)?;
        std::fs::rename(temp, &path)?;
    }
    open(path)
}

#[derive(Clone, Copy)]
pub enum Command {
    Open,
    Demo,
    Dimension,
    Load,
    Save,
    Export,
    Delete,
    Image,
    Filter,
}

pub fn run(
    action: Command,
    world: Option<Arc<World>>,
    selection: Arc<Selection>,
    query: String,
    display: tiles::Display,
) -> Result<Update> {
    let dialog = rfd::FileDialog::new();
    match action {
        Command::Open => {
            return dialog
                .set_title("Open a Java world or region directory")
                .pick_folder()
                .map_or(Ok(Update::Cancelled), open);
        }
        Command::Demo => return demo(),
        Command::Load => {
            let Some(p) = dialog.add_filter("MCA selection", &["csv"]).pick_file() else {
                return Ok(Update::Cancelled);
            };
            return Ok(Update::Selection(Selection::load(&p)?));
        }
        _ => {}
    }
    let w = world.context("Open a world first")?;
    if matches!(action, Command::Dimension) {
        let next = (w.dimension + 1) % w.dimensions.len();
        return Ok(Update::Opened(Arc::new(World::open_dimension(
            &w.base,
            Some(&w.dimensions[next].0),
        )?)));
    }
    if matches!(action, Command::Filter) {
        return Ok(Update::Selection(Query::parse(&query)?.run(&w, None)?));
    }
    anyhow::ensure!(
        w.count_selected(&selection) > 0,
        "Select chunks on the map first"
    );
    let path = match action {
        Command::Save => dialog
            .add_filter("MCA selection", &["csv"])
            .set_file_name("selection.csv")
            .save_file(),
        Command::Image => dialog
            .add_filter("PNG map", &["png"])
            .set_file_name("map.png")
            .save_file(),
        Command::Export => dialog
            .set_title("Choose a new directory name for selected chunks")
            .set_file_name("Selected chunks")
            .save_file(),
        Command::Delete => dialog
            .set_title("Choose a new directory for the world without selected chunks")
            .set_file_name("Trimmed world")
            .save_file(),
        _ => unreachable!(),
    };
    let Some(path) = path else {
        return Ok(Update::Cancelled);
    };
    match action {
        Command::Save => {
            let mut tmp = tempfile::NamedTempFile::new_in(path.parent().context("invalid file")?)?;
            selection.write(std::io::BufWriter::new(&mut tmp))?;
            tmp.persist_noclobber(&path)?;
        }
        Command::Image => {
            tiles::export_image(&w, &selection, &path, &tiles::cache_path()?, display)?
        }
        Command::Export => operations::apply(&w, &selection, Edit::Export, &path)?,
        Command::Delete => operations::apply(&w, &selection, Edit::Delete, &path)?,
        _ => unreachable!(),
    }
    Ok(Update::Done(format!("Saved {}", path.display())))
}

#[derive(Deserialize, Default)]
struct Time {
    #[serde(rename = "InhabitedTime", default)]
    ticks: i64,
    #[serde(rename = "Level")]
    level: Option<Box<Time>>,
}
static HEAT: OnceLock<Result<Heat, String>> = OnceLock::new();
pub fn render(
    root: &Path,
    r: Region,
    heat: bool,
    display: tiles::Display,
) -> Result<Arc<RenderImage>> {
    let cache = Tiles::open(root, &tiles::cache_path()?, display)?;
    let mut rgba = cache.tile(r)?;
    if heat {
        let gpu = HEAT
            .get_or_init(|| Heat::new().map_err(|e| e.to_string()))
            .as_ref()
            .map_err(|s| anyhow::anyhow!("{s}"))?;
        let mut reader = Reader::open(&root.join("region"), r)?;
        let mut values = [0; 1024];
        let (mut buf, mut raw) = (Vec::new(), Vec::new());
        for i in reader.mask.indices() {
            reader.decode(i, &mut buf, &mut raw)?;
            let t: Time = fastnbt::from_bytes(&raw)?;
            values[i] = t.level.as_deref().unwrap_or(&t).ticks.clamp(0, 12000) as u32;
        }
        rgba = gpu.blend(&rgba, &values)?;
    }
    for pixel in rgba.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2)
    }
    let bitmap = image::RgbaImage::from_raw(512, 512, rgba).context("invalid map pixels")?;
    Ok(Arc::new(RenderImage::new([image::Frame::new(bitmap)])))
}
