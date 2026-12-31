#![cfg_attr(all(windows, feature = "windowed"), windows_subsystem = "windows")]
mod alternate;
#[cfg(feature = "desktop")]
mod clipboard;
#[cfg(feature = "desktop")]
mod desktop;
mod input_paths;
#[cfg(all(feature = "desktop", windows))]
mod java_clipboard;
#[cfg(feature = "desktop")]
mod jobs;
mod language;
#[cfg(feature = "desktop")]
mod recent;
mod threads;
mod trace;
#[cfg(feature = "desktop")]
mod viewport;
use anyhow::{Context, Result, bail};
use clap::{Parser, ValueEnum};
use mca_selector::operations::{Changes, Edit, LinkScope, apply_with_writers};
use mca_selector::{
    fixture,
    query::Query,
    selection::Selection,
    world::{Overrides, World},
};
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, ValueEnum, PartialEq)]
enum Mode {
    /// Open the native editor with a world or region folder.
    Open,
    /// Generate a disposable sample world in a new folder.
    Fixture,
    /// Print the catalog selected by --locale.
    #[value(name = "printTranslation")]
    PrintTranslation,
    /// List translation keys.
    #[value(name = "printTranslationKeys")]
    PrintTranslationKeys,
    /// Report missing translations.
    #[value(name = "printMissingTranslations")]
    PrintMissingTranslations,
    /// Merge a translation batch into complete catalogs in a new folder.
    #[value(name = "importTranslations")]
    ImportTranslations,
    /// Report the indexed regions and chunks in a dimension.
    Scan,
    /// Sum unscaled overlay values over the selected generated chunks.
    Sum,
    /// Save matching chunk coordinates as a CSV file.
    Select,
    /// Render a PNG of the selected area.
    Image,
    /// Warm the tile cache or export PNG tiles with -o.
    Cache,
    /// Remove cached tiles for the specified area.
    ClearCache,
    /// Copy the selected chunks to a new world.
    Export,
    /// Create a copy without the selected chunks.
    Delete,
    /// Paste chunks from --source-world into a new copy of --world.
    Import,
    /// Apply --fields or a change script to a new copy.
    Change,
    /// Rewrite selected regions in a new copy without unused sectors.
    #[value(alias = "defragment")]
    Compact,
    /// Exchange two chunks or move one to a selected empty position in a new copy.
    Swap,
}

#[derive(Clone, Copy, Debug, ValueEnum, PartialEq)]
enum OverlayStyle {
    /// Smooth the hue gradient between chunks like MCA Selector 2.9.
    Smooth,
    /// Extend smooth non-script overlays across region boundaries.
    Continuous,
    /// Display each chunk independently, at 68 percent opacity.
    Chunks,
}

#[derive(Parser)]
#[command(
    name = "MCA Selector",
    version,
    disable_version_flag = true,
    about = "MCA Selector • Native Minecraft world tools"
)]
struct Args {
    /// Choose an operation. Omit to open the desktop editor when available.
    #[arg(long, short)]
    mode: Option<Mode>,
    /// Write CLI or desktop timings to the local app data directory.
    #[arg(long, short)]
    debug: bool,
    /// Reparse joined arguments using the quoting rules of MCA Selector 2.9.
    #[arg(long, conflicts_with = "trusted_groovy_jar")]
    use_alternative_command_parsing: bool,
    /// Print version.
    #[arg(long, short = 'v', visible_short_alias = 'V', action = clap::ArgAction::Version)]
    version: Option<bool>,
    /// Translation locale, for example de_DE or zh_TW.
    #[arg(long)]
    locale: Option<String>,
    /// UTF-8 file containing locale headers and key;value lines for importTranslations.
    #[arg(long, requires = "mode", conflicts_with = "locale")]
    import_file: Option<PathBuf>,
    /// Input world or dimension folder. For imports, the destination world to copy.
    #[arg(long, short)]
    world: Option<PathBuf>,
    /// Dimension name, such as the_nether or the_end.
    #[arg(long)]
    dimension: Option<String>,
    #[command(flatten)]
    inputs: input_paths::InputPaths,
    /// New output file or directory. World edits always write a separate copy.
    #[arg(long, short, visible_alias = "output-world")]
    output: Option<PathBuf>,
    /// Export terrain into this new directory.
    #[arg(long, requires = "output")]
    output_region: Option<PathBuf>,
    /// Export POI into this new directory.
    #[arg(long, requires = "output")]
    output_poi: Option<PathBuf>,
    /// Export entities into this new directory.
    #[arg(long, requires = "output")]
    output_entities: Option<PathBuf>,
    /// Filter expression. With a desktop world, prefill the filter without running it.
    #[arg(long, short)]
    query: Option<String>,
    /// MCA Selector alias for --change-script in change mode or --filter-script elsewhere.
    #[arg(long,conflicts_with_all=["filter_script","change_script"],requires="mode")]
    script: Option<PathBuf>,
    /// Run explicitly supplied script files with a trusted MCA Selector jar.
    /// Unrestricted code execution with your account permissions. Requires Java.
    #[arg(long, requires = "mode")]
    trusted_groovy_jar: Option<PathBuf>,
    /// Load a UTF-8 boolean expression to select chunks.
    #[arg(long, conflicts_with = "query", requires = "mode")]
    filter_script: Option<PathBuf>,
    /// Load a UTF-8 script that edits terrain, entities and POI together in change mode.
    #[arg(long, conflicts_with = "fields", requires = "mode")]
    change_script: Option<PathBuf>,
    /// Read the integer expression for a Script overlay from a UTF-8 file.
    #[arg(long, conflicts_with = "overlay_data", requires = "overlay_type")]
    overlay_script: Option<PathBuf>,
    /// Input CSV. With a desktop world, load this selection after the map opens.
    #[arg(long, short, visible_alias = "input")]
    selection: Option<PathBuf>,
    /// Expand matches by a radius of 0 to 128 chunks.
    #[arg(long, short, default_value_t = 0)]
    radius: i32,
    /// In import or swap mode, update nearby structure links in the output copy.
    #[arg(long, requires = "mode")]
    move_structure_references: bool,
    /// In delete mode, remove nearby structure links to deleted chunks.
    #[arg(long, requires = "mode")]
    prune_structure_references: bool,
    /// With --move-structure-references or --prune-structure-references, scan the whole dimension.
    #[arg(long, requires = "mode")]
    include_distant_links: bool,
    /// In select mode only, add all chunks linked via matching structure starts.
    #[arg(long, requires = "mode")]
    include_structures: bool,
    /// In select mode, follow structure links and include generated chunks inside piece bounds.
    #[arg(long, requires = "mode")]
    include_structure_pieces: bool,
    /// In select mode, deselect structures that cross the selection boundary.
    #[arg(long, requires = "mode", conflicts_with_all = ["include_structures", "include_structure_pieces"])]
    exclude_partial_structures: bool,
    /// Write one PNG cache level (1, 2, 4, 8, 16 or 32). Omit to write all six.
    #[arg(long, requires = "output")]
    zoom_level: Option<usize>,
    /// Map PNG resolution in blocks per pixel (1, 2, 4, 8 or 16). Defaults to 1.
    #[arg(long, requires = "mode")]
    blocks_per_pixel: Option<mca_selector::tiles::PngScale>,
    /// Width and depth of a sample world in regions (1 to 64).
    #[arg(long, default_value_t = 2)]
    side: i32,
    /// Generate varied terrain for a sample world.
    #[arg(long)]
    terrain: bool,
    #[command(flatten)]
    threads: threads::Limits,
    /// Shade the map according to the slope of the terrain (true/1 or false/0).
    #[arg(long, default_value_t = true, action = clap::ArgAction::Set, value_parser = shading_flag)]
    render_shade: bool,
    /// Highest block Y to render. Layer and cave views default to 319.
    #[arg(long, allow_hyphen_values = true)]
    render_height: Option<i32>,
    /// Look for the first cave floor below a roof.
    #[arg(long, conflicts_with = "render_layer_only")]
    render_caves: bool,
    /// Render only the horizontal layer at --render-height.
    #[arg(long)]
    render_layer_only: bool,
    /// Vary water color by depth (true/1 or false/0).
    #[arg(long, default_value_t = true, action = clap::ArgAction::Set, value_parser = shading_flag)]
    render_water_shade: bool,
    /// Vary brightness by elevation (true/1 or false/0).
    #[arg(long, default_value_t = true, action = clap::ArgAction::Set, value_parser = shading_flag)]
    render_height_shade: bool,
    /// Overlay to draw or sum, such as InhabitedTime or #Blocks.
    #[arg(long)]
    overlay_type: Option<String>,
    /// Overlay interpolation for PNG files. Defaults to smooth.
    #[arg(long, value_enum, requires = "overlay_type")]
    overlay_style: Option<OverlayStyle>,
    /// Comma-separated block IDs for #Blocks or an NBT path for Path.
    #[arg(long, requires = "overlay_type")]
    overlay_data: Option<String>,
    /// Value at the low end of the color scale.
    #[arg(long, requires = "overlay_type", allow_negative_numbers = true)]
    overlay_min_value: Option<String>,
    /// Value at the high end of the color scale.
    #[arg(long, requires = "overlay_type", allow_negative_numbers = true)]
    overlay_max_value: Option<String>,
    /// Hue at the minimum value, from 0 to 1.
    #[arg(long, requires = "overlay_type", default_value_t = 0.6666667)]
    overlay_min_hue: f32,
    /// Hue at the maximum value, from 0 to 1.
    #[arg(long, requires = "overlay_type", default_value_t = 0.0)]
    overlay_max_hue: f32,
    /// Changes to apply, for example InhabitedTime=1200.
    #[arg(long)]
    fields: Option<String>,
    /// Create missing fields where the chunk format permits.
    #[arg(long)]
    force: bool,
    /// Allow imported chunks to replace existing terrain in the output copy.
    #[arg(long)]
    overwrite: bool,
    /// World or dimension to copy chunks from in import mode.
    #[arg(long)]
    source_world: Option<PathBuf>,
    /// Override the import source's terrain directory.
    #[arg(long, requires = "source_world")]
    source_region: Option<PathBuf>,
    /// Override the import source's POI directory.
    #[arg(long, requires = "source_world")]
    source_poi: Option<PathBuf>,
    /// Override the import source's entity directory.
    #[arg(long, requires = "source_world")]
    source_entities: Option<PathBuf>,
    /// Filter the imported chunks in their original coordinates.
    #[arg(long)]
    source_selection: Option<PathBuf>,
    /// Dimension to read from --source-world.
    #[arg(long)]
    source_dimension: Option<String>,
    /// Move imported chunks east by this many chunks. Use negative values for west.
    #[arg(long, default_value_t = 0, allow_negative_numbers = true)]
    x_offset: i32,
    /// Move imported chunks south by this many chunks. Use negative values for north.
    #[arg(long, default_value_t = 0, allow_negative_numbers = true)]
    z_offset: i32,
    /// Move imported sections vertically in 16-block steps.
    #[arg(long, default_value_t = 0, allow_negative_numbers = true)]
    y_offset: i32,
    /// Source section indices or inclusive ranges (e.g. -2:0,3,9:).
    #[arg(long, allow_hyphen_values = true)]
    sections: Option<String>,
}

fn shading_flag(value: &str) -> Result<bool, &'static str> {
    if value == "1" || value.eq_ignore_ascii_case("true") {
        Ok(true)
    } else if value == "0" || value.eq_ignore_ascii_case("false") {
        Ok(false)
    } else {
        Err("expected true, false, 1 or 0")
    }
}

fn save_selection(path: &std::path::Path, selected: &Selection, present: u64) -> Result<()> {
    selected.save_csv(path, &Default::default())?;
    let positions = selected
        .regions
        .values()
        .map(|m| u64::from(m.len()))
        .sum::<u64>();
    if !selected.inverted && positions != present {
        println!(
            "{} ({})",
            quantity(positions, "position"),
            quantity(present, "generated chunk")
        );
    } else {
        println!("{}", quantity(present, "chunk"));
    }
    Ok(())
}

fn quantity(n: u64, unit: &str) -> String {
    let suffix = if n == 1 { "" } else { "s" };
    format!("{n} {unit}{suffix}")
}

#[cfg(all(windows, feature = "package-cli", not(feature = "desktop")))]
mod launcher;

impl Args {
    fn from_command_line() -> Result<Self> {
        let argv: Vec<_> = std::env::args_os().collect();
        let Some((name, args)) = argv
            .split_first()
            .filter(|(_, args)| args.iter().any(|arg| arg == alternate::FLAG))
        else {
            // Preserve native paths and argument boundaries in ordinary commands.
            return Ok(Self::parse_from(argv));
        };
        let mut line = String::new();
        for arg in args {
            line.push(' ');
            line.push_str(
                arg.to_str()
                    .context("Alternative parsing requires Unicode arguments")?,
            );
        }
        let words = alternate::split(&line).map_err(anyhow::Error::msg)?;
        let parsed = Self::parse_from(
            std::iter::once(name.clone()).chain(words.into_iter().map(Into::into)),
        );
        anyhow::ensure!(
            parsed.use_alternative_command_parsing,
            "Pass {} outside quoted arguments",
            alternate::FLAG
        );
        Ok(parsed)
    }

    fn opens_editor(&self) -> bool {
        matches!(self.mode, None | Some(Mode::Open))
    }

    fn resolve_inputs(&mut self) -> Result<()> {
        anyhow::ensure!(
            self.import_file.is_none() || self.mode == Some(Mode::ImportTranslations),
            "--import-file requires importTranslations mode"
        );
        // The desktop loader accepts a standard region directory directly.
        // Let its worker locate the world and dimension. In particular, don't
        // use the parent of an arbitrary custom layer as the world to copy.
        if self.opens_editor()
            && self.world.is_none()
            && let Some(region) = self.inputs.region.take()
        {
            anyhow::ensure!(
                region.file_name().is_some_and(|name| name == "region"),
                "Specify --world with --region for a custom terrain directory"
            );
            self.world = Some(region);
        }
        anyhow::ensure!(
            self.world.is_some() || !self.inputs.paths().any(),
            "Layer overrides require --world or a region folder to open"
        );
        anyhow::ensure!(
            self.mode == Some(Mode::Import)
                || (self.x_offset == 0
                    && self.z_offset == 0
                    && self.y_offset == 0
                    && self.sections.is_none()
                    && self.source_selection.is_none()
                    && self.source_dimension.is_none()
                    && self.source_world.is_none()
                    && !self.overwrite),
            "source, overwrite and offset options require import mode"
        );
        if self.opens_editor() {
            anyhow::ensure!(
                self.trusted_groovy_jar.is_none(),
                "--trusted-groovy-jar requires a command-line script operation"
            );
            anyhow::ensure!(
                self.output.is_none() && self.fields.is_none() && !self.force,
                "Open mode cannot write an output or change a world"
            );
        }
        Ok(())
    }
}

fn main() -> Result<()> {
    let mut args = Args::from_command_line()?;
    args.resolve_inputs()?;
    #[cfg(all(windows, feature = "package-cli", not(feature = "desktop")))]
    if args.opens_editor() {
        return launcher::launch();
    }
    let log = trace::Trace::open(args.debug)?;
    log.event(format_args!(
        "MCA Selector {} mode={:?}",
        env!("CARGO_PKG_VERSION"),
        args.mode
    ));
    let result = run(args, &log);
    log.event(format_args!(
        "result={}",
        if result.is_ok() { "ok" } else { "error" }
    ));
    result
}

fn run(mut args: Args, log: &trace::Trace) -> Result<()> {
    #[cfg(not(feature = "desktop"))]
    if args.mode == Some(Mode::Open) {
        bail!("Open mode requires the desktop build or the Windows ZIP");
    }
    anyhow::ensure!(
        args.blocks_per_pixel.is_none() || args.mode == Some(Mode::Image),
        "--blocks-per-pixel requires image mode"
    );
    anyhow::ensure!(
        !args.move_structure_references || matches!(args.mode, Some(Mode::Swap | Mode::Import)),
        "--move-structure-references requires swap mode or import mode"
    );
    anyhow::ensure!(
        !args.prune_structure_references || args.mode == Some(Mode::Delete),
        "--prune-structure-references requires delete mode"
    );
    anyhow::ensure!(
        !args.include_distant_links
            || args.move_structure_references
            || args.prune_structure_references,
        "--include-distant-links requires --move-structure-references or --prune-structure-references"
    );
    anyhow::ensure!(
        !(args.include_structures
            || args.include_structure_pieces
            || args.exclude_partial_structures)
            || args.mode == Some(Mode::Select),
        "--include-structures, --include-structure-pieces and --exclude-partial-structures require select mode. Review the output CSV before editing."
    );
    match args.mode {
        Some(Mode::ImportTranslations) => {
            let file = args
                .import_file
                .as_deref()
                .context("--import-file required")?;
            return language::import(file, args.output.as_deref());
        }
        Some(Mode::PrintTranslationKeys) => return language::print_keys(std::io::stdout().lock()),
        Some(Mode::PrintMissingTranslations) => {
            return language::print_missing(std::io::stdout().lock());
        }
        Some(Mode::PrintTranslation) => {
            let code = args.locale.as_deref().context("--locale required")?;
            if code == "updateResources" {
                return language::export(
                    args.output
                        .as_deref()
                        .context("--output must specify a new language folder")?,
                );
            }
            let lang = language::LANGUAGES[language::index(code)?];
            use std::io::Write;
            std::io::stdout().lock().write_all(lang.text.as_bytes())?;
            return Ok(());
        }
        _ => {}
    }
    use mca_selector::script::read_file;
    if let Some(path) = args.script.take() {
        if args.mode == Some(Mode::Change) {
            anyhow::ensure!(args.fields.is_none(), "Choose --fields or --script");
            args.change_script = Some(path);
        } else {
            anyhow::ensure!(args.query.is_none(), "Choose --query or --script");
            args.filter_script = Some(path);
        }
    }
    let trusted = args.trusted_groovy_jar.as_deref();
    anyhow::ensure!(
        trusted.is_none()
            || args.filter_script.is_some()
            || args.change_script.is_some()
            || args.overlay_script.is_some(),
        "--trusted-groovy-jar requires an explicit standalone script file"
    );
    let script_file = |path: &std::path::Path| -> Result<String> {
        let source = read_file(path)?;
        Ok(if trusted.is_some() {
            source
        } else {
            format!("Script: {source}")
        })
    };
    if let Some(path) = &args.filter_script {
        anyhow::ensure!(
            !matches!(args.mode, Some(Mode::Scan | Mode::Fixture)),
            "Filter scripts need a selection operation"
        );
        args.query = Some(script_file(path)?);
    }
    if let Some(path) = &args.change_script {
        anyhow::ensure!(
            args.mode == Some(Mode::Change),
            "--change-script requires change mode"
        );
        args.fields = Some(script_file(path)?);
    }
    if let Some(path) = &args.overlay_script {
        anyhow::ensure!(
            matches!(args.mode, Some(Mode::Image | Mode::Sum))
                && args
                    .overlay_type
                    .as_ref()
                    .is_some_and(|m| m.eq_ignore_ascii_case("Script")),
            "Use --overlay-type Script in image or sum mode"
        );
        args.overlay_data = Some(read_file(path)?);
    }
    anyhow::ensure!(
        args.zoom_level.is_none() || args.mode == Some(Mode::Cache),
        "--zoom-level requires cache mode"
    );
    let output_layers = Overrides {
        region: args.output_region.as_deref(),
        poi: args.output_poi.as_deref(),
        entities: args.output_entities.as_deref(),
    };
    anyhow::ensure!(
        args.mode == Some(Mode::Export) || !output_layers.any(),
        "output layer overrides require export mode"
    );
    let limits = args.threads;
    #[cfg(feature = "desktop")]
    if args.opens_editor() {
        let language = args.locale.as_deref().map(language::index).transpose()?;
        return desktop::launch(
            desktop::Startup::from_args(args)?,
            language,
            limits,
            log.enabled().then(|| log.clone()),
        );
    }
    limits.initialize()?;
    use mca_selector::groovy::{Script, ScriptConfig};
    let script_config = |terrain| ScriptConfig::Command {
        process: limits.process,
        write: limits.write,
        debug: args.debug,
        terrain,
    };
    let sections = mca_selector::sections::Sections::parse(
        args.sections.as_deref().unwrap_or(":"),
        args.y_offset,
    )?;
    anyhow::ensure!(
        args.overlay_style.is_none() || args.mode == Some(Mode::Image),
        "--overlay-style requires image mode"
    );
    let (overlay, overlay_source) = if let Some(metric) = args.overlay_type.as_deref() {
        use mca_selector::overlay::{Metric, Overlay};
        anyhow::ensure!(
            matches!(args.mode, Some(Mode::Image | Mode::Sum)),
            "overlay options require image or sum mode"
        );
        let metric = Metric::parse(metric)?;
        let overlay = if args.mode == Some(Mode::Sum) {
            Overlay::preset(metric)
        } else {
            let overlay = Overlay::parse(
                metric,
                args.overlay_min_value
                    .as_deref()
                    .context("missing minimum")?,
                args.overlay_max_value
                    .as_deref()
                    .context("missing maximum")?,
                Some((args.overlay_min_hue, args.overlay_max_hue)),
            )?;
            match args.overlay_style.unwrap_or(OverlayStyle::Smooth) {
                OverlayStyle::Continuous => overlay.continuous(),
                style => overlay.with_smoothing(style == OverlayStyle::Smooth),
            }
        };
        // Validate native inputs before indexing. Leave trusted scripts
        // dormant until the filter has finished and the output is ready.
        match (args.overlay_data.as_deref(), trusted) {
            (Some(data), Some(jar)) if args.overlay_script.is_some() => {
                (Some(overlay), Some((jar, data)))
            }
            (Some(data), _) => (Some(overlay.with_data(data)?), None),
            (None, _) if overlay.metric.default_data().is_some() => {
                anyhow::bail!("{} requires --overlay-data", overlay.metric.name())
            }
            (None, _) => (Some(overlay), None),
        }
    } else {
        (None, None)
    };
    let output = || args.output.as_deref().context("--output required");
    let layers = args.inputs.paths();
    if args.mode == Some(Mode::Fixture) {
        anyhow::ensure!(!layers.any(), "Cannot override fixture input directories");
        return fixture::generate(output()?, args.side, args.terrain);
    }
    let path = args.world.as_deref().context("--world required")?;
    if args.mode == Some(Mode::Select)
        && args.source_world.is_none()
        && args.filter_script.is_none()
        && overlay.is_none()
        && !args.include_structures
        && !args.include_structure_pieces
        && !args.exclude_partial_structures
        && let Some(q) = args.query.as_deref()
        && let Some(query) = mca_selector::query::CsvQuery::parse(q)?
    {
        let limit = args.selection.as_deref().map(Selection::load).transpose()?;
        let progress = mca_selector::query::Progress::default();
        let (selected, present, headers) = query.select(
            path,
            args.dimension.as_deref(),
            layers,
            limit.as_ref(),
            args.radius,
            &progress,
        )?;
        log.event(format_args!(
            "cached_terrain_headers={headers} verified_coordinate_regions={}",
            progress.verified_regions()
        ));
        log.event(format_args!(
            "coordinate selection regions={} chunks={} workers={}",
            selected.regions.len(),
            present,
            rayon::current_num_threads()
        ));
        return save_selection(output()?, &selected, present);
    }
    let world = World::open_layers(path, args.dimension.as_deref(), layers)?;
    log.event(format_args!(
        "index regions={} chunks={} workers={} writers={}",
        world.regions.len(),
        world.count,
        rayon::current_num_threads(),
        limits.writers()
    ));
    if args.mode == Some(Mode::Scan) {
        println!(
            "{} | {}",
            quantity(world.regions.len() as u64, "region"),
            quantity(world.count, "chunk")
        );
        return Ok(());
    }
    use mca_selector::tiles::{Display, VerticalView};
    let y = args.render_height.unwrap_or(319);
    let view = if args.render_caves {
        VerticalView::Caves(y)
    } else if args.render_layer_only {
        VerticalView::Layer(y)
    } else if args.render_height.is_some() {
        VerticalView::Below(y)
    } else {
        VerticalView::Surface
    };
    let display = Display {
        view,
        shading: args.render_shade,
        water: args.render_water_shade,
        altitude: args.render_height_shade,
    };
    let selection = args.selection.as_deref().map(Selection::load).transpose()?;
    let (mut limit, destination) = if args.mode == Some(Mode::Import) {
        (
            args.source_selection
                .as_deref()
                .map(Selection::load)
                .transpose()?,
            selection,
        )
    } else {
        (selection, None)
    };
    let source = args
        .source_world
        .as_deref()
        .map(|p| {
            World::open_layers(
                p,
                args.source_dimension.as_deref(),
                Overrides {
                    region: args.source_region.as_deref(),
                    poi: args.source_poi.as_deref(),
                    entities: args.source_entities.as_deref(),
                },
            )
        })
        .transpose()?;
    let filter_world = if args.mode == Some(Mode::Import) {
        source.as_ref().context("--source-world required")?
    } else {
        &world
    };
    let restricted = args.query.is_some() || limit.is_some();
    let mut selected = match (args.query.as_deref(), trusted) {
        (Some(q), Some(jar)) if args.filter_script.is_some() => {
            mca_selector::groovy::filter_script(
                Script {
                    jar,
                    source: q,
                    config: script_config(None),
                },
                filter_world,
                limit.as_ref(),
                &Default::default(),
            )?
        }
        // A direct sum must see the same selection as saving the query
        // to CSV first, including sidecar records and vacant positions.
        (Some(q), _) if matches!(args.mode, Some(Mode::Select | Mode::Sum)) => {
            let progress = mca_selector::query::Progress::default();
            let selection = Query::parse_for_world(q, filter_world, None)?.select_with_cache(
                filter_world,
                limit.as_ref(),
                &progress,
            )?;
            log.event(format_args!(
                "verified_coordinate_regions={}",
                progress.verified_regions()
            ));
            selection
        }
        (Some(q), _) => {
            Query::parse_for_world(q, filter_world, None)?.run(filter_world, limit.as_ref())?
        }
        (None, _)
            if limit.is_none()
                && matches!(
                    args.mode,
                    Some(
                        Mode::Compact
                            | Mode::Import
                            | Mode::Change
                            | Mode::Image
                            | Mode::Sum
                            | Mode::Cache
                            | Mode::ClearCache
                    )
                ) =>
        {
            Selection {
                inverted: true,
                ..Default::default()
            }
        }
        (None, _) => limit.take().context("specify --selection or --query")?,
    };
    selected = selected.expand_within(args.radius, limit.as_ref())?;
    drop(limit);
    let refine_structures =
        args.include_structures || args.include_structure_pieces || args.exclude_partial_structures;
    if refine_structures {
        use mca_selector::structures::{Coverage, StructureRule};
        let rule = if args.exclude_partial_structures {
            StructureRule::ExcludePartial
        } else if args.include_structure_pieces {
            StructureRule::Include(Coverage::ReferencesAndPieces)
        } else {
            StructureRule::Include(Coverage::References)
        };
        selected = rule.apply(filter_world, selected, &Default::default())?;
    }
    log.event(format_args!(
        "selection regions={} inverted={}",
        selected.regions.len(),
        selected.inverted
    ));
    let overlay_script = overlay_source.map(|(jar, source)| {
        // Java 2.9 disables slope and water shading for caves and single
        // layers. Altitude shading is independent.
        let mut script_view = display;
        if args.render_caves || args.render_layer_only {
            script_view.shading = false;
            script_view.water = false;
        }
        Script {
            jar,
            source,
            config: script_config(Some(script_view)),
        }
    });
    let scope = LinkScope::include_distant(args.include_distant_links);
    let apply = |world: &World, selection: &Selection, edit: Edit<'_>, output: &std::path::Path| {
        apply_with_writers(world, selection, edit, output, limits.writers())
    };
    match args.mode {
        Some(Mode::Cache) if args.output.is_some() => {
            let count = mca_selector::cache_export::export_cache(
                &world,
                &selected,
                output()?,
                display,
                args.zoom_level,
            )?;
            println!("Exported {}", quantity(count as u64, "PNG tile"));
        }
        Some(Mode::Cache | Mode::ClearCache) => {
            use mca_selector::tiles::{Tiles, cache_path};
            let db = cache_path()?;
            if args.mode == Some(Mode::Cache) {
                let count = Tiles::warm(&world, &db, display, &selected)?;
                println!("Rendered {}", quantity(count as u64, "region"));
            } else {
                let count = Tiles::open_world(&world, &db, display)?.clear(&selected)?;
                println!("Cleared {}", quantity(count as u64, "cached tile"));
            }
        }
        Some(Mode::Sum) => {
            let stats = match overlay_script {
                Some(script) => mca_selector::overlay::Overlay::script_statistics(
                    script,
                    &world,
                    (restricted || refine_structures).then_some(&selected),
                    &Default::default(),
                )?,
                None => {
                    let progress = mca_selector::query::Progress::default();
                    let overlay = overlay.context("--overlay-type required for sum")?;
                    let stats = if restricted || refine_structures {
                        overlay.statistics(&world, &selected, Some(&progress))?
                    } else {
                        overlay.whole_dimension_statistics(&world, Some(&progress))?
                    };
                    log.event(format_args!(
                        "verified_activity_regions={}",
                        progress.verified_regions()
                    ));
                    stats
                }
            };
            println!("{}", stats.sum);
        }
        Some(Mode::Image) => mca_selector::tiles::PngExport {
            display,
            overlay: overlay.as_ref(),
            scale: args
                .blocks_per_pixel
                .unwrap_or(mca_selector::tiles::PngScale::FULL),
        }
        .save_with_script(
            &world,
            &selected,
            output()?,
            &mca_selector::tiles::cache_path()?,
            &Default::default(),
            overlay_script,
        )?,
        Some(Mode::Select) => {
            save_selection(output()?, &selected, world.count_selected(&selected))?
        }
        Some(Mode::Export) => mca_selector::operations::export_layers(
            &world,
            &selected,
            output()?,
            limits.writers(),
            output_layers,
        )?,
        Some(Mode::Delete) => {
            let edit = if args.prune_structure_references {
                Edit::DeleteLinked(scope)
            } else {
                Edit::Delete
            };
            apply(&world, &selected, edit, output()?)?;
        }
        Some(Mode::Compact) => apply(&world, &selected, Edit::Compact, output()?)?,
        Some(Mode::Import) => apply(
            &world,
            &selected,
            Edit::Paste {
                offset: (args.x_offset, args.z_offset),
                destination: destination.as_ref(),
                sections: (!sections.all() || args.y_offset != 0).then_some(&sections),
                source: filter_world,
                overwrite: args.overwrite,
                structure_links: args.move_structure_references.then_some(scope),
            },
            output()?,
        )?,
        Some(Mode::Swap) => {
            let edit = if args.move_structure_references {
                Edit::SwapLinked(scope)
            } else {
                Edit::Swap
            };
            apply(&world, &selected, edit, output()?)?;
        }
        Some(Mode::Change) => {
            let target = output()?;
            let fields = args.fields.as_deref().context("--fields required")?;
            let changes = match trusted {
                Some(jar) if args.change_script.is_some() => Changes::trusted_script(
                    Script {
                        jar,
                        source: fields,
                        config: script_config(None),
                    },
                    restricted,
                )?,
                _ => Changes::parse(fields, args.force)?.with_script_selection(restricted),
            };
            if changes.forces_blending() {
                eprintln!("Warning: {}", mca_selector::changes::fields::BLEND_NOTICE);
            }
            apply(&world, &selected, Edit::Change(&changes), target)?;
        }
        _ => bail!("select a mode with --mode"),
    }
    Ok(())
}

#[cfg(test)]
mod cli_options {
    use super::{Args, Mode};
    use clap::{CommandFactory, Parser, ValueEnum, error::ErrorKind};
    use std::path::Path;

    #[test]
    fn version_and_help_exit_before_loading_a_world() {
        for option in ["-v", "-V", "--version"] {
            let reply = Args::try_parse_from(["mca-selector", option])
                .err()
                .unwrap();
            assert_eq!(reply.kind(), ErrorKind::DisplayVersion);
            assert_eq!(
                reply.to_string().trim(),
                concat!("MCA Selector ", env!("CARGO_PKG_VERSION"))
            );
        }
        for option in ["-h", "--help"] {
            let reply = Args::try_parse_from(["mca-selector", option])
                .err()
                .unwrap();
            assert_eq!(reply.kind(), ErrorKind::DisplayHelp);
        }
    }

    #[test]
    fn open_mode_resolves_only_standard_terrain_without_a_world() {
        let parse = |options: &[&str]| -> anyhow::Result<Args> {
            let mut args = Args::try_parse_from(options)?;
            args.resolve_inputs()?;
            Ok(args)
        };
        for mode in [vec!["app"], vec!["app", "-m", "open"]] {
            let mut args = mode;
            args.extend([
                "--region",
                "My world/region",
                "--poi",
                "custom poi",
                "--entities",
                "other entities",
            ]);
            let open = parse(&args).unwrap();
            assert!(open.opens_editor());
            assert_eq!(open.world.as_deref(), Some(Path::new("My world/region")));
            assert!(open.inputs.region.is_none());
            assert_eq!(open.inputs.poi.as_deref(), Some(Path::new("custom poi")));
            assert_eq!(
                open.inputs.entities.as_deref(),
                Some(Path::new("other entities"))
            );
        }
        let explicit = parse(&[
            "app",
            "--mode",
            "open",
            "--world",
            "My world",
            "--region",
            "other terrain",
        ])
        .unwrap();
        assert!(explicit.opens_editor());
        assert_eq!(explicit.world.as_deref(), Some(Path::new("My world")));
        assert_eq!(
            explicit.inputs.region.as_deref(),
            Some(Path::new("other terrain"))
        );
        for args in [
            &["app", "-m", "open", "--region", "custom"][..],
            &["app", "-m", "open", "--poi", "custom"],
            &["app", "-m", "open", "--entities", "custom"],
            &["app", "-m", "scan", "--region", "My world/region"],
            &["app", "-m", "delete", "--region", "My world/region"],
            &["app", "-m", "open", "-w", "My world", "-o", "out"],
            &["app", "-m", "open", "--source-world", "Source"],
            &["app", "-m", "open", "--overwrite"],
            &["app", "-m", "open", "--force"],
            &["app", "-m", "open", "--fields", "InhabitedTime=0"],
            &["app", "-m", "open", "--trusted-groovy-jar", "tools.jar"],
        ] {
            assert!(parse(args).is_err(), "{args:?}");
        }
    }

    #[test]
    fn image_shading_accepts_java_booleans_and_keeps_explicit_layer_settings() {
        let parse = |options: &[&str]| {
            Args::try_parse_from(
                ["app", "-m", "image"]
                    .into_iter()
                    .chain(options.iter().copied()),
            )
            .map(|a| [a.render_shade, a.render_water_shade, a.render_height_shade])
        };
        assert_eq!(parse(&[]).unwrap(), [true; 3]);
        let flags = [
            "--render-shade",
            "--render-water-shade",
            "--render-height-shade",
        ];
        for (i, flag) in flags.into_iter().enumerate() {
            for value in ["true", "TRUE", "TrUe", "1"] {
                assert_eq!(parse(&[flag, value]).unwrap(), [true; 3]);
            }
            let mut expected = [true; 3];
            expected[i] = false;
            for value in ["false", "FALSE", "FaLsE", "0"] {
                assert_eq!(
                    parse(&["--render-layer-only", flag, value]).unwrap(),
                    expected
                );
            }
            for value in ["2", "01", "yes", "off", " true", "false "] {
                assert_eq!(
                    parse(&[flag, value]).unwrap_err().kind(),
                    ErrorKind::ValueValidation
                );
            }
        }
    }

    #[test]
    fn short_options_match_the_java_selector() {
        let args = Args::try_parse_from([
            "mca-selector",
            "-d",
            "-m",
            "select",
            "-w",
            "World A",
            "-r",
            "12",
            "-q",
            "Status = full",
            "-s",
            "limit.csv",
            "-o",
            "output.csv",
        ])
        .unwrap();
        assert!(args.debug);
        assert_eq!(args.mode, Some(Mode::Select));
        assert_eq!(args.world.as_deref(), Some(Path::new("World A")));
        assert_eq!(args.radius, 12);
        assert_eq!(args.query.as_deref(), Some("Status = full"));
        assert_eq!(args.selection.as_deref(), Some(Path::new("limit.csv")));
        assert_eq!(args.output.as_deref(), Some(Path::new("output.csv")));
    }

    #[test]
    fn all_options_and_modes_explain_their_purpose() {
        let mut command = Args::command();
        command.build();
        for option in command.get_arguments() {
            assert!(option.get_help().is_some(), "{}", option.get_id());
        }
        for mode in Mode::value_variants() {
            assert!(
                mode.to_possible_value().unwrap().get_help().is_some(),
                "{mode:?}"
            );
        }
    }
}
