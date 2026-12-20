use anyhow::{Context, Result, bail};
use clap::{Parser, ValueEnum};
use mca_selector::operations::{Changes, Edit, apply};
use mca_selector::{fixture, query::Query, selection::Selection, world::World};
use std::path::PathBuf;

#[derive(Clone, Copy, ValueEnum, PartialEq)]
enum Mode {
    Fixture,
    Scan,
    Select,
    Export,
    Delete,
    Import,
    Change,
    Compact,
}

#[derive(Parser)]
#[command(version, about = "MCA Selector • Native Minecraft world tools")]
struct Args {
    #[arg(long, short)]
    mode: Option<Mode>,
    #[arg(long, short)]
    world: Option<PathBuf>,
    #[arg(long, short)]
    output: Option<PathBuf>,
    #[arg(long, short)]
    query: Option<String>,
    #[arg(long, short)]
    selection: Option<PathBuf>,
    #[arg(long, short, default_value_t = 0)]
    radius: i32,
    #[arg(long, default_value_t = 2)]
    side: i32,
    #[arg(long)]
    terrain: bool,
    #[arg(long)]
    process_threads: Option<usize>,
    #[arg(long)]
    fields: Option<String>,
    #[arg(long)]
    force: bool,
    #[arg(long)]
    overwrite: bool,
    #[arg(long)]
    source_world: Option<PathBuf>,
}

fn main() -> Result<()> {
    let args = Args::parse();
    if let Some(n) = args.process_threads {
        anyhow::ensure!((1..=128).contains(&n), "thread count out of range");
        rayon::ThreadPoolBuilder::new()
            .num_threads(n)
            .build_global()?;
    }
    let output = || args.output.as_deref().context("--output required");
    if args.mode == Some(Mode::Fixture) {
        return fixture::generate(output()?, args.side, args.terrain);
    }
    let world = World::open(args.world.as_deref().context("--world required")?)?;
    if args.mode == Some(Mode::Scan) {
        println!("{} regions | {} chunks", world.regions.len(), world.count);
        return Ok(());
    }
    let limit = args.selection.as_deref().map(Selection::load).transpose()?;
    let source = args.source_world.as_deref().map(World::open).transpose()?;
    let filter_world = if args.mode == Some(Mode::Import) {
        source.as_ref().context("--source-world required")?
    } else {
        &world
    };
    let selected = match args.query {
        Some(ref q) => Query::parse(q)?.run(filter_world, limit.as_ref())?,
        None if limit.is_none()
            && matches!(args.mode, Some(Mode::Compact | Mode::Import | Mode::Change)) =>
        {
            Selection {
                inverted: true,
                ..Default::default()
            }
        }
        None => limit.context("specify --selection or --query")?,
    }
    .expand(args.radius)?;
    match args.mode {
        Some(Mode::Select) => {
            let path = output()?;
            let mut tmp = tempfile::NamedTempFile::new_in(
                path.parent().unwrap_or(std::path::Path::new(".")),
            )?;
            selected.write(std::io::BufWriter::new(&mut tmp))?;
            tmp.persist_noclobber(path)?;
            println!("{} chunks", world.count_selected(&selected));
        }
        Some(Mode::Export) => apply(&world, &selected, Edit::Export, output()?)?,
        Some(Mode::Delete) => apply(&world, &selected, Edit::Delete, output()?)?,
        Some(Mode::Compact) => apply(&world, &selected, Edit::Compact, output()?)?,
        Some(Mode::Import) => apply(
            &world,
            &selected,
            Edit::Import {
                source: filter_world,
                overwrite: args.overwrite,
            },
            output()?,
        )?,
        Some(Mode::Change) => apply(
            &world,
            &selected,
            Edit::Change(&Changes::parse(
                args.fields.as_deref().context("--fields required")?,
                args.force,
            )?),
            output()?,
        )?,
        _ => bail!("select a mode with --mode"),
    }
    Ok(())
}
