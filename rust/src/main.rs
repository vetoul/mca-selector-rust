use anyhow::{Context, Result, bail};
use clap::{Parser, ValueEnum};
use mca_selector::{fixture, query::Query, selection::Selection, world::World};
use std::path::PathBuf;

#[derive(Clone, Copy, ValueEnum, PartialEq)]
enum Mode {
    Fixture,
    Scan,
    Select,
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
    let selected = match args.query {
        Some(ref q) => Query::parse(q)?.run(&world, limit.as_ref())?,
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
        _ => bail!("select a mode with --mode"),
    }
    Ok(())
}
