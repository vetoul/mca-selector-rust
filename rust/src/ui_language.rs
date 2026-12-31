//! The GPUI event loop owns the active language. Dialog workers take an
//! immutable snapshot. Map workers and the CLI use language-independent keys.
use super::*;
use crate::language::LANGUAGES;
use std::cell::RefCell;

const LABELS: &[(&str, &str)] = &[
    ("Unsaved script", "dialog.unsaved_script.title"),
    (
        "There is an unsaved script.",
        "dialog.unsaved_script.header",
    ),
    ("Unsaved selection", "dialog.unsaved_selection.title"),
    (
        "There is an unsaved selection.",
        "dialog.unsaved_selection.header",
    ),
    ("Summing selection…", "dialog.progress.title.summing"),
    ("Opening world…", "dialog.progress.title.loading_world"),
    ("Writing image…", "dialog.progress.title.saving_image"),
    ("Entities", "dialog.settings.world.paths.entities"),
    ("Paths", "dialog.settings.world.paths"),
    ("Show log file", "dialog.settings.global.misc.show_log_file"),
    ("POI", "dialog.settings.world.paths.poi"),
    ("Script", "dialog.edit_overlays.tab_script"),
    ("Reading chunk data…", "dialog.edit_nbt.placeholder.loading"),
    ("New", "menu.file.new"),
    ("Save screenshot", "menu.view.save_screenshot"),
    ("Reload", "menu.view.reload"),
    ("Open world", "menu.file.open_world"),
    ("Tools", "menu.tools"),
    ("View", "menu.view"),
    ("Select structures", "menu.view.select_structures"),
    ("PROCESSING", "dialog.settings.tab_processing"),
    ("Max files", "dialog.settings.processing.files.max_files"),
    ("Save", "menu.file.save"),
    ("Language", "dialog.settings.global.language"),
    ("Settings", "menu.file.settings"),
    ("About", "dialog.about.title"),
    ("Go to", "menu.view.goto"),
    ("Block coordinates", "menu.view.coordinates"),
    ("Filter chunks", "dialog.filter_chunks.title"),
    ("Select", "dialog.filter_chunks.select"),
    ("Dynamic", "menu.view.coordinate_style.dynamic"),
    ("Edge", "menu.view.coordinate_style.edge"),
    ("Grid", "menu.view.coordinate_style.grid"),
    ("World", "dialog.settings.tab_world"),
    ("WORLD", "dialog.settings.tab_world"),
    ("SELECTION", "menu.selection"),
    ("Switch dimension", "menu.file.open_dimension"),
    ("Open dimension", "menu.file.open_dimension"),
    ("Select dimension", "dialog.select_world.title"),
    ("SCRIPT", "dialog.edit_overlays.tab_script"),
    ("Subtract", "dialog.import_selection.subtract"),
    ("CHUNK FILTER", "dialog.filter_chunks.title"),
    ("RADIUS IN CHUNKS", "dialog.filter_chunks.selection_radius"),
    ("Export chunks", "dialog.export_chunks_confirmation.title"),
    ("WORLD TOOLS", "menu.tools"),
    ("Edit chunk NBT", "menu.tools.edit_nbt"),
    ("Sum selection", "menu.tools.sum_selection"),
    ("Copy total", "dialog.error.button.copy_to_clipboard"),
    ("Copy chunks", "menu.selection.copy_chunks"),
    ("Import folder", "menu.tools.import_chunks"),
    (
        tools_panel::COMMAND_WARNING,
        "dialog.import_chunks_confirmation.warning",
    ),
    ("Overwrite", "dialog.import_selection.overwrite"),
    ("Swap two selected chunks", "menu.tools.swap_chunks"),
    ("CHANGE CHUNK DATA", "menu.tools.change_fields"),
    ("Cancel", "button.cancel"),
    ("OK", "button.ok"),
    ("Error", "dialog.error.title"),
    ("VALUE", "dialog.edit_array.value"),
    ("Array length", "dialog.request_number.title.array_length"),
    ("MAP VIEW", "menu.view"),
    ("GO TO", "menu.view.goto"),
    ("BLOCK COORDINATES", "menu.view.coordinates"),
    (
        "Smooth rendering",
        "dialog.settings.rendering.smooth.smooth_rendering",
    ),
    ("Shade", "dialog.settings.rendering.shade"),
    ("Clear cache", "menu.view.clear_cache"),
    (
        "LOW DETAIL ZOOM LEVEL",
        "dialog.settings.rendering.zoom_level.low_detail_zoom_level",
    ),
    (
        "LOW DETAIL COLOR",
        "dialog.settings.rendering.zoom_level.low_detail_color",
    ),
    (
        "Show nonexistent regions",
        "dialog.settings.rendering.background.show_nonexistent_regions",
    ),
    (
        "BACKGROUND PATTERN",
        "dialog.settings.rendering.background.background_pattern",
    ),
    ("Reset", "dialog.settings.reset"),
    ("Icon size", "dialog.settings.rendering.structure_icon_size"),
    (
        "Border size",
        "dialog.settings.rendering.structure_icon_border_size",
    ),
    (
        "Chunk color",
        "dialog.settings.global.selection.chunk_color",
    ),
    (
        "Region color",
        "dialog.settings.global.selection.region_color",
    ),
    (
        "Pasted chunks color",
        "dialog.settings.global.selection.pasted_chunks_color",
    ),
    ("Reset zoom", "menu.view.reset_zoom"),
    ("Chunk grid", "menu.view.chunk_grid"),
    ("Region grid", "menu.view.region_grid"),
    ("region", "status.region"),
    ("chunk", "status.chunk"),
    ("regions", "status.region"),
    ("chunks", "status.chunk"),
    ("selected", "status.selected"),
    ("Region", "status.region"),
    ("Chunk", "status.chunk"),
    ("Block", "status.block"),
];

#[derive(Default)]
struct Text {
    index: usize,
    labels: HashMap<&'static str, &'static str>,
}

impl Text {
    fn load(index: usize) -> Self {
        if index == 0 {
            return Self::default();
        }
        let catalog: HashMap<_, _> = LANGUAGES[index].rows().collect();
        let mut labels = HashMap::new();
        for &(source, key) in LABELS {
            if let Some(&value) = catalog.get(key).filter(|s| !s.is_empty()) {
                labels.insert(source, value);
            }
        }
        for row in include_str!("../data/native.tsv").lines().skip(1) {
            let mut words = row.split('\t');
            if let Some(source) = words.next()
                && let Some(value) = words.nth(index - 1).filter(|s| !s.is_empty())
            {
                labels.insert(source, value);
            }
        }
        Self { index, labels }
    }
}

thread_local! {static CURRENT: RefCell<Arc<Text>> = RefCell::default();}

/// Capture now, on the UI thread. Each job runs on a fresh thread, so
/// this copy cannot affect another job or a subsequent language change.
pub(super) fn worker<T>(job: impl FnOnce() -> T) -> impl FnOnce() -> T {
    let snapshot = CURRENT.with_borrow(Arc::clone);
    move || {
        CURRENT.set(snapshot);
        job()
    }
}

pub(super) fn set(index: usize) {
    CURRENT.set(Arc::new(Text::load(index)));
}
pub(super) fn current() -> usize {
    CURRENT.with_borrow(|t| t.index)
}
pub(crate) fn tr(value: &str) -> &str {
    CURRENT
        .with_borrow(|t| t.labels.get(value).copied())
        .unwrap_or(value)
}

/// The command line and saved presets keep Java's metric identifiers.
pub(super) fn metric_key(metric: mca_selector::overlay::Metric) -> &'static str {
    use mca_selector::overlay::Metric;
    match metric {
        Metric::InhabitedTime => "Activity",
        Metric::LastUpdate => "Last update",
        Metric::Timestamp => "Timestamp",
        Metric::DataVersion => "Data version",
        Metric::Entities => "Entities",
        Metric::BlockEntities => "Block entities",
        Metric::AverageHeight => "Average height",
        Metric::Blocks => "Block count",
        Metric::Path => "NBT path",
        Metric::Script => "Script",
    }
}

pub(super) fn metric_label(metric: mca_selector::overlay::Metric) -> &'static str {
    tr(metric_key(metric))
}

pub(super) fn region_error(message: &str, r: Region, error: &anyhow::Error) -> String {
    format!("{}   ·   {}, {}   /   {error:#}", tr(message), r.0, r.1)
}

pub(super) fn selection_message(before: u64, after: u64) -> String {
    let delta = before.abs_diff(after);
    let sign = if after > before {
        "+"
    } else if after < before {
        "−"
    } else {
        "±"
    };
    format!(
        "{}   ·   {sign}{} {}",
        tr("Selection updated"),
        formatted(delta),
        ui_numbers::chunk_unit(delta)
    )
}

pub(crate) fn saved_message(path: &std::path::Path) -> String {
    format!("{}   ·   {}", tr("Saved"), path.display())
}

pub(crate) fn copied_message(count: u64, hint: &'static str) -> String {
    format!(
        "{}   ·   {}   ·   {}",
        tr("Chunks copied"),
        formatted(count),
        tr(hint)
    )
}

pub(super) fn script_message(target: ScriptTarget, name: &str) -> String {
    let action = match target {
        ScriptTarget::Filter => tr("Run filter").to_owned(),
        ScriptTarget::Overlay => tr("Apply overlay").to_owned(),
        ScriptTarget::Change => format!(
            "{} / {}",
            tr(ChangeScope::Selected.label()),
            tr(ChangeScope::Dimension.label()),
        ),
    };
    // Keep the action visible even when a long file name is truncated.
    format!("{}   →   {action}   ·   {name}", tr("Script loaded"))
}

pub(super) fn panel_width() -> f32 {
    if current() == 0 { 272. } else { 346. }
}

impl Studio {
    pub(super) fn languages(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let pick = current();
        div()
            .id("languages")
            .w(px(panel_width()))
            .flex_none()
            .h_full()
            .bg(rgb(PANEL))
            .border_r_1()
            .border_color(rgb(EDGE))
            .flex()
            .flex_col()
            .p_4()
            .gap_3()
            .child(
                row()
                    .child(label("Language"))
                    .child(div().flex_1())
                    .child(button(cx, "Back", Action::Languages, false)),
            )
            .child(
                div()
                    .id("language-list")
                    .overflow_y_scroll()
                    .flex_1()
                    .min_h_0()
                    .child(div().flex().flex_col().gap_1().children(
                        LANGUAGES.iter().enumerate().map(|(i, lang)| {
                            let active = i == pick;
                            div()
                                .id(lang.code)
                                .flex()
                                .items_center()
                                .justify_between()
                                .cursor_pointer()
                                .h(px(34.))
                                .px_3()
                                .rounded_md()
                                .bg(rgb(if active { ACCENT } else { PANEL }))
                                .hover(move |s| s.bg(rgb(if active { 0x93f2da } else { 0x35475b })))
                                .text_color(rgb(if active { BASE } else { FG }))
                                .child(lang.name)
                                .child(
                                    div()
                                        .text_size(px(11.))
                                        .text_color(rgb(if active { 0x103a31 } else { MUTED }))
                                        .child(lang.code),
                                )
                                .on_click(cx.listener(move |this, _, win, cx| {
                                    this.act(Action::SetLanguage(i), win, cx)
                                }))
                        }),
                    )),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{LABELS, LANGUAGES, Text};
    use std::collections::HashSet;
    #[test]
    fn saves_folder_labels_distinguish_the_default_location_from_opening_a_world() {
        use super::{set, tr};
        for (index, lang) in LANGUAGES.iter().enumerate() {
            set(index);
            let label = tr("Saves folder");
            assert_ne!(label, tr("Choose folder"), "{}", lang.code);
            assert_eq!(label == "Saves folder", index == 0, "{}", lang.code);
            if lang.code == "es_ES" {
                assert_eq!(label, "Carpeta de mundos");
            }
        }
        set(0);
    }

    #[test]
    fn background_dialogs_use_the_language_at_launch() {
        use super::{current, set, tr, worker};
        for (index, language) in LANGUAGES.iter().enumerate() {
            set(index);
            let job = worker(move || {
                assert_eq!(current(), index);
                for key in [
                    "Edited chunk",
                    "Matching chunks",
                    "Selected chunks",
                    "Trimmed world",
                    "Imported world",
                    "Swapped world",
                    "Compacted world",
                    "Edited world",
                ] {
                    let suggestion = tr(key);
                    assert_eq!(suggestion.trim(), suggestion);
                    assert!(!suggestion.is_empty() && !suggestion.ends_with('.'));
                    assert!(!suggestion.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|']));
                    assert!(!suggestion.chars().any(char::is_control));
                    if index != 0 {
                        assert_ne!(suggestion, key);
                    }
                }
                for key in [
                    "Open a Java world or region directory",
                    "Choose a source world or dimension",
                    "Choose the source world or dimension for the Java selection",
                    "Save as a new world outside the original",
                    "Choose a new directory name for selected chunks",
                    "Choose a new directory for the world without selected chunks",
                    "Open a local script",
                    "Load CSV",
                    "Save CSV",
                    "Save PNG",
                    "Save screenshot",
                    "Export matching chunks to a new folder ({count})",
                    "Save a new world without matching chunks ({count})",
                ] {
                    let title = tr(key);
                    assert!(!title.trim().is_empty() && !title.contains('\0'));
                    if index == 0 {
                        assert_eq!(title, key);
                    } else {
                        assert_ne!(title, key, "{} {key}", language.code);
                    }
                    assert_eq!(
                        title.matches("{count}").count(),
                        key.matches("{count}").count()
                    );
                }
            });
            let next = (index + 1) % LANGUAGES.len();
            set(next);
            std::thread::spawn(job).join().unwrap();
            assert_eq!(current(), next);
        }
    }

    #[test]
    fn translated_map_errors_preserve_coordinates_paths_and_cause() {
        use super::{Region, region_error, set};
        let path = r"C:\地图\region\r.-41.27.mca";
        let error = anyhow::anyhow!("invalid tag 17").context(path);
        for (index, language) in LANGUAGES.iter().enumerate() {
            set(index);
            for key in ["Could not load map tile", "Could not load map markers"] {
                let message = region_error(key, Region(-41, 27), &error);
                assert_eq!(message.starts_with(key), index == 0, "{}", language.code);
                assert!(message.ends_with(&format!("-41, 27   /   {path}: invalid tag 17")));
            }
        }
        set(0);
    }

    #[test]
    fn selection_results_use_localized_counts_without_signed_overflow() {
        use super::{selection_message, set, tr};
        set(0);
        assert_eq!(selection_message(2, 1), "Selection updated   ·   −1 chunk");
        assert_eq!(selection_message(1, 1), "Selection updated   ·   ±0 chunks");
        assert_eq!(
            selection_message(0, u64::MAX),
            "Selection updated   ·   +18,446,744,073,709,551,615 chunks"
        );
        set(crate::language::index("de_DE").unwrap());
        assert!(selection_message(1, 1001).ends_with(&format!("+1.000 {}", tr("chunks"))));
        set(0);
    }

    #[test]
    fn results_keep_user_paths_and_shortcuts_in_all_languages() {
        use super::{copied_message, saved_message, set, tr, worker};
        let path = std::path::Path::new(r"C:\Worlds\{count}\世界\Stadt.csv");
        for (index, lang) in LANGUAGES.iter().enumerate() {
            set(index);
            let get_result =
                worker(move || (saved_message(path), copied_message(1, "Ctrl+V to place")));
            let expected = (saved_message(path), copied_message(1, "Ctrl+V to place"));
            assert!(expected.0.ends_with(path.to_str().unwrap()));
            assert!(expected.1.contains("Ctrl+V"));
            assert!(tr("Source path included for Java 2.9").contains("Java 2.9"));
            if index > 0 {
                for key in [
                    "Saved",
                    "Chunks copied",
                    "Screenshot saved",
                    "Only in this window",
                    "Cached tiles removed",
                    "Regions rendered",
                    "Ctrl+V to place",
                ] {
                    assert_ne!(tr(key), key, "{} {key}", lang.code);
                }
            }
            set((index + 1) % LANGUAGES.len());
            assert_eq!(std::thread::spawn(get_result).join().unwrap(), expected);
        }
        set(0);
    }

    #[test]
    fn loaded_scripts_show_the_actual_actions_and_keep_the_file_name() {
        use super::{ScriptTarget, script_message, set, tr};
        let name = "世界 {run} — filter.rhai";
        for (index, lang) in LANGUAGES.iter().enumerate() {
            set(index);
            let run = script_message(ScriptTarget::Filter, name);
            let apply = script_message(ScriptTarget::Overlay, name);
            let change = script_message(ScriptTarget::Change, name);
            for message in [&run, &apply, &change] {
                assert!(message.starts_with(tr("Script loaded")));
                assert!(message.ends_with(name));
                if index != 0 {
                    assert!(!message.contains("Script loaded"), "{}", lang.code);
                }
            }
            assert!(run.contains(tr("Run filter")));
            assert!(apply.contains(tr("Apply overlay")));
            assert!(change.contains(tr("Selection only")));
            assert!(change.contains(tr("Whole dimension")));
        }
        set(0);
    }

    #[test]
    fn desktop_commands_and_selection_errors_have_localized_labels() {
        use super::{ChangeScope, Command, set, tr};
        for (i, language) in LANGUAGES.iter().enumerate() {
            set(i);
            for command in [
                Command::Open,
                Command::Demo,
                Command::Reload,
                Command::Save,
                Command::Export,
                Command::ExportMatches,
                Command::TrimMatches,
                Command::Delete,
                Command::DeleteLinked,
                Command::Image(mca_selector::tiles::PngScale::FULL),
                Command::Source,
                Command::Paste,
                Command::Compact,
                Command::Warm,
                Command::Swap,
                Command::SwapLinked,
                Command::Change(ChangeScope::Selected),
                Command::Change(ChangeScope::Dimension),
            ] {
                let key = command.progress_label();
                assert!(!tr(key).trim().is_empty());
                assert_eq!(tr(key) == key, i == 0, "{} {key}", language.code);
            }
            assert_ne!(
                tr(Command::TrimMatches.progress_label()),
                tr(Command::Delete.progress_label()),
                "{}",
                language.code
            );
            for key in [
                "Enter a radius between 0 and 128 chunks",
                "Enter a radius above zero to grow the selection",
                "No chunks matched the filter",
                "Entity and POI records only",
                "Move chunk",
                "Move with structure links",
                "Moving a chunk in a new copy…",
                "Select two existing chunks or one chunk and one empty position",
                "Source files changed. Reload the source world and copy the chunks again.",
                "Clipboard entry expired. Copy the chunks again.",
                "Swap with structure links",
                "Update structure links",
                "Include distant links",
                "Scans the entire dimension. Links far outside the selection may change.",
                "Remove chunks and links",
                "Saves a copy without selected chunks or nearby structure links to them.",
                "Also updates links in nearby chunks. Their blocks stay in place.",
                "Select exactly one existing chunk to inspect",
                "Finish adding the tag first",
                "No tag changes to save",
                "Choose a different row",
                "Already at the root",
                "Place copied chunks on the map first",
                "Could not load some settings.",
                "Could not save settings.",
                "Choose an existing saves folder.",
                "Could not update recent worlds",
                "Chunks to import",
                "Empty locations",
                "Skipped (occupied)",
                "To overwrite",
                "Outside world limits",
                "overlay minimum must be below maximum",
                "Remove a preset before adding another",
                "Scripts are session only",
                "Switch overlays before saving. Scripts are session only.",
            ] {
                assert_eq!(tr(key) == key, i == 0, "{} {key}", language.code);
            }
            assert!(tr("Enter a radius between 0 and 128 chunks").contains("128"));
        }
        set(0);
    }

    #[test]
    fn snbt_examples_label_the_type_the_editor_will_parse() {
        for (kind, input) in super::tag_editor::SNBT_EXAMPLES {
            let value = fastsnbt::from_str::<fastnbt::Value>(input).unwrap();
            assert_eq!(mca_selector::tags::kind(&value), kind);
        }
        for (index, lang) in LANGUAGES.iter().enumerate().skip(1) {
            let pack = Text::load(index);
            let mut names = HashSet::new();
            for (kind, _) in super::tag_editor::SNBT_EXAMPLES {
                assert!(names.insert(pack.labels[kind]), "{}", lang.code);
            }
        }
    }

    #[test]
    fn keep_input_syntax_in_translated_hints() {
        for (source, tokens) in [
            (
                "Enter block X, Z or use c X Z for a chunk and r X Z for a region.",
                &["X, Z", "c X Z", "r X Z"][..],
            ),
            (
                "Use region, entities or poi. Add .size to count entries.",
                &["region", "entities", "poi", ".size"][..],
            ),
            (
                "Return an integer using region, entities, poi, x or z.",
                &["region", "entities", "poi", "x", "z"][..],
            ),
            (
                mca_selector::changes::fields::BLEND_NOTICE,
                &["ForceBlend", "DataVersion", "4317", "4323", "4189"][..],
            ),
            (
                "Use #RRGGBB or add two digits for opacity, from 00 to FF.",
                &["#RRGGBB", "00", "FF"][..],
            ),
            (
                "Region coverage   ·   Ctrl+click to zoom to terrain",
                &["Ctrl+"][..],
            ),
            ("Shift+Enter for a new line", &["Shift+Enter"][..]),
            ("Enter a color such as #00A300", &["#00A300"][..]),
            (
                "Enter a selection color as #RRGGBB or #RRGGBBAA",
                &["#RRGGBB", "#RRGGBBAA"][..],
            ),
            ("Set both hues from 0 to 1", &["0", "1"][..]),
            ("hues must range from 0 to 1", &["0", "1"][..]),
            ("Overlay data exceeds 4096 bytes", &["4096"][..]),
            ("Field command exceeds 64 KiB", &["64 KiB"][..]),
            ("Use the text editor for more than 128 fields", &["128"][..]),
            (
                mca_selector::changes::fields::BLEND_CONFLICT,
                &["ForceBlend", "DataVersion"][..],
            ),
            (
                mca_selector::changes::fields::STATUS_CONFLICT,
                &["Status", "FixStatus", "DataVersion"][..],
            ),
            ("VALUE IN SNBT", &["SNBT"][..]),
            ("expected a byte such as 1b", &["1b"][..]),
            ("expected a long such as 1L", &["1L"][..]),
            ("Enter a whole number from 0 to {max}", &["0", "{max}"][..]),
            ("Did you mean {field}?", &["{field}"][..]),
            ("Use {field} only once.", &["{field}"][..]),
            ("Input exceeds {max} characters", &["{max}"][..]),
            ("Switch to {raw} to edit or copy tags", &["{raw}"][..]),
        ] {
            for (i, lang) in LANGUAGES.iter().enumerate().skip(1) {
                let translated = Text::load(i).labels[source];
                for token in tokens {
                    assert!(
                        translated.contains(token),
                        "{} {translated} needs {token}",
                        lang.code
                    );
                }
            }
        }
    }

    #[test]
    fn overlay_labels_are_distinct_and_preserve_command_names() {
        use mca_selector::overlay::Metric;
        for (index, lang) in LANGUAGES.iter().enumerate() {
            super::set(index);
            let mut labels = HashSet::new();
            for metric in Metric::ALL {
                let title = super::metric_label(metric);
                assert!(labels.insert(title), "{} {title}", lang.code);
                assert_eq!(Metric::parse(metric.name()).unwrap(), metric);
            }
            if index != 0 {
                assert_eq!(super::metric_label(Metric::Script), super::tr("SCRIPT"));
            }
        }
        super::set(0);
    }

    #[test]
    fn selection_modes_are_distinct_from_grid_controls() {
        for (index, language) in LANGUAGES.iter().enumerate() {
            super::set(index);
            let chunk = super::tr("Chunk mode");
            let region = super::tr("Region mode");
            assert_ne!(chunk, region, "{}", language.code);
            for grid in ["Chunk grid", "Region grid", "Grid"].map(super::tr) {
                assert_ne!(grid, chunk, "{}", language.code);
                assert_ne!(grid, region, "{}", language.code);
            }
            if index > 0 {
                assert_ne!(chunk, "Chunk mode", "{}", language.code);
                assert_ne!(region, "Region mode", "{}", language.code);
            }
        }
        super::set(0);
    }

    #[test]
    fn localized_actions_and_progress_keep_their_distinct_meanings() {
        for (index, language) in LANGUAGES.iter().enumerate().skip(1) {
            let pack = Text::load(index);
            for (a, b) in [
                ("Use filter", "Run filter"),
                ("Parent", "Move up"),
                ("Back", "Undo"),
                ("Cancel", "Undo"),
                ("Delete", "Cancel"),
                ("Delete", "Undo"),
                ("Delete", "Redo"),
                ("Reset markers", "Reset"),
                ("Reset colors", "Reset"),
                ("Reset markers", "Reset colors"),
                ("Choose a Java Edition save to begin", "Open world"),
                ("Open recent", "Open world"),
                ("CHUNK OVERLAY", "Overlay"),
                ("Opening world…", "Reloading world…"),
                ("Writing image…", "Saving map screenshot…"),
                ("Copying selected chunks…", "Copying matching chunks…"),
                ("Process threads", "Write threads"),
            ] {
                assert_ne!(
                    pack.labels[a], pack.labels[b],
                    "{} {a} / {b}",
                    language.code
                );
            }
            if language.code == "it_IT" {
                assert_eq!(pack.labels["Delete"], "Elimina");
            }
            for label in [
                "Delete",
                "Open recent",
                "Copying selected chunks…",
                "Process threads",
                "Write threads",
            ] {
                assert_ne!(pack.labels[label], label, "{} {label}", language.code);
            }
        }
    }

    #[test]
    fn every_mapped_label_is_present_in_every_catalog() {
        let mut rows = include_str!("../data/native.tsv").lines();
        let header: Vec<_> = rows.next().unwrap().split('\t').collect();
        assert_eq!(header, LANGUAGES.iter().map(|l| l.code).collect::<Vec<_>>());
        let mut keys = HashSet::new();
        for row in rows {
            let entries: Vec<_> = row.split('\t').collect();
            assert_eq!(entries.len(), LANGUAGES.len(), "{}", entries[0]);
            assert!(entries.iter().all(|w| !w.trim().is_empty()));
            assert!(keys.insert(entries[0]));
        }
        for (index, lang) in LANGUAGES.iter().enumerate().skip(1) {
            let pack = Text::load(index);
            for &(source, _) in LABELS {
                assert!(pack.labels.contains_key(source), "{} {source}", lang.code);
            }
            for key in &keys {
                assert!(pack.labels.contains_key(key));
            }
            let mut titles = HashSet::new();
            for (_, title, _) in mca_selector::structures::HiddenGroups::default().entries() {
                assert!(titles.insert(pack.labels[title]), "{} {title}", lang.code);
            }
        }
    }
}
