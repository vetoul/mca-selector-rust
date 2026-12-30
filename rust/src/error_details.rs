//! The map and NBT editor share a single-line status area. Keep the
//! message attached to the rendered button, even if a later job finishes
//! before the user answers the native prompt.
use super::*;
use mca_selector::changes::fields::{self, DuplicateField, InvalidAssignment, Problem};
use mca_selector::query::syntax::{FIELDS, FieldSpec, FilterInput, Op, SyntaxProblem};
use std::borrow::Cow;
use std::cmp::Ordering;

// Only suggest a unique, close spelling. Bound the edit-distance work
// even when a script or file path was pasted into the field position.
fn suggested_field(name: &str, names: impl Iterator<Item = &'static str>) -> Option<&'static str> {
    if !(3..=32).contains(&name.len())
        || !name
            .bytes()
            .all(|c| c.is_ascii_alphabetic() || matches!(c, b'#' | b'_'))
    {
        return None;
    }
    let mut best = if name.len() >= 7 { 3 } else { 2 };
    let mut candidate = None;
    let name = name.to_ascii_lowercase();
    for field in names {
        if field.len().abs_diff(name.len()) > best {
            continue;
        }
        let distance = strsim::osa_distance(&name, &field.to_ascii_lowercase());
        match distance.cmp(&best) {
            Ordering::Less => {
                best = distance;
                candidate = Some(field);
            }
            Ordering::Equal => candidate = None,
            Ordering::Greater => {}
        }
    }
    candidate
}

fn suggested_filter(name: &str) -> Option<&'static str> {
    suggested_field(name, FIELDS.iter().map(|f| f.name))
}

pub(super) fn assignment_hint(issue: &InvalidAssignment) -> String {
    let hint = match &issue.problem {
        Problem::Assignment => tr("Enter field=value pairs, separated by commas.").to_owned(),
        Problem::Name(name) => match suggested_field(name, fields::FIELDS.iter().map(|f| f.name)) {
            Some(field) => tr("Did you mean {field}?").replace("{field}", field),
            None => tr("Check the field name.").to_owned(),
        },
        Problem::Value(field) => format!(
            "{}   ·   {}   ·   {}",
            tr("Invalid value"),
            tr("Example"),
            field.example_command()
        ),
        Problem::Missing(symbol) => tr("Close the value with {symbol}").replace("{symbol}", symbol),
        Problem::Extra(symbol) => {
            tr("Remove the extra {symbol}").replace("{symbol}", &symbol.to_string())
        }
        Problem::Mismatch { found, expected } => tr("Replace {found} with {expected}")
            .replace("{found}", &found.to_string())
            .replace("{expected}", &expected.to_string()),
    };
    format!("{} {}   ·   {hint}", tr("Field"), issue.index + 1)
}

fn property_choices(values: &[&str]) -> String {
    // Only compress complete runs of canonical integers. A gap or a
    // different spelling can be meaningful in an SNBT string.
    if values.len() >= 6
        && let Ok(first) = values[0].parse::<u16>()
        && values
            .iter()
            .enumerate()
            .all(|(i, &value)| (usize::from(first) + i).to_string() == value)
    {
        return format!("'{first}'–'{}'", values[values.len() - 1]);
    }
    format!("'{}'", values.join("', '"))
}

fn property_hint(problem: &mca_selector::changes::PropertyProblem, key: &str) -> String {
    use mca_selector::changes::PropertyProblem;
    match problem {
        PropertyProblem::Unknown(names) => {
            if let Some(name) = suggested_field(key, names.iter().copied()) {
                tr("Did you mean {field}?").replace("{field}", name)
            } else {
                format!(
                    "{}   ·   {}",
                    tr("Choose a block property."),
                    names.join(", ")
                )
            }
        }
        PropertyProblem::Value(values) => {
            // These are literal SNBT strings in every locale, including
            // booleans and numbers. Quote them so they can be pasted back.
            format!(
                "{}   ·   {key}   ·   {}",
                tr("Choose a property value."),
                property_choices(values)
            )
        }
        PropertyProblem::NotString => tr("Put block property values in quotes.").to_owned(),
    }
}

fn operator_hint(field: &FieldSpec) -> String {
    let choices = field
        .operators
        .iter()
        .map(|op| op.label())
        .collect::<Vec<_>>()
        .join("  ");
    format!(
        "{}   ·   {}   ·   {choices}",
        tr("Use one of these operators."),
        field.name
    )
}

fn value_hint(field: &FieldSpec, op: Op, hint: &str) -> String {
    let example = match field.name {
        "InhabitedTime" | "LastUpdate" => r#""1 minute""#,
        "Timestamp" => r#""2025-01-31 12:30:00""#,
        "Selection" => r#""selection.csv""#,
        "Custom" => r#""return true""#,
        _ => field.initial,
    };
    format!(
        "{}   ·   {}   ·   {} {} {example}",
        tr(hint),
        tr("Example"),
        field.name,
        op.label()
    )
}

fn filter_hint(problem: &FilterInput) -> String {
    match problem {
        FilterInput::Field(name) => match suggested_filter(name) {
            Some(field) => tr("Did you mean {field}?").replace("{field}", field),
            None => tr("Check the filter name.").to_owned(),
        },
        FilterInput::Comparator(field, _) | FilterInput::Unsupported(field, _) => {
            operator_hint(field)
        }
        FilterInput::Value(field, op) => value_hint(field, *op, "Invalid value"),
    }
}

fn syntax_hint(problem: &SyntaxProblem) -> String {
    let key = match problem {
        SyntaxProblem::MissingOperator(field) => return operator_hint(field),
        SyntaxProblem::MissingValue(field, op) | SyntaxProblem::ReservedValue(field, op) => {
            // An incomplete predicate has not reached operator validation yet.
            if !field.operators.contains(op) {
                return operator_hint(field);
            }
            return value_hint(field, *op, "Enter a value after the filter comparison");
        }
        SyntaxProblem::Incomplete => "incomplete filter",
        SyntaxProblem::Parenthesis => "expected closing parenthesis",
        SyntaxProblem::Quote => "unterminated quote",
        SyntaxProblem::Length => "Shorten the filter or split it into steps.",
        SyntaxProblem::Depth => "Use fewer nested conditions.",
        SyntaxProblem::Trailing => "Join conditions with AND or OR, or remove the extra text.",
        SyntaxProblem::Script => "Edit scripts in text mode.",
        SyntaxProblem::Representation => "Check quotes and backslashes in the value.",
    };
    tr(key).to_owned()
}

/// Only decorate known validation failures. Raw paths, scripts and nested OS
/// messages must reach the Details dialog without substring substitution.
pub(super) fn job_error(error: &anyhow::Error) -> String {
    if let Some(problem) = error.downcast_ref::<mca_selector::query::ChunkReadError>() {
        let (x, z) = problem.chunk;
        let hint = tr("Could not read chunk {chunk}.").replace("{chunk}", &format!("{x}, {z}"));
        return format!("{hint}\n{error:#}");
    }
    if let Some(problem) = error.downcast_ref::<preferences::SaveFailure>() {
        let hint = match problem {
            preferences::SaveFailure::Database => "Could not save settings.",
            preferences::SaveFailure::Folder => "Choose an existing saves folder.",
        };
        return format!("{}\n{error:#}", tr(hint));
    }
    if let Some(input) = error.downcast_ref::<mca_selector::tags::ScalarError>() {
        use mca_selector::tags::ScalarError::*;
        let hint = match input {
            Integer(min, max) => format!("{}   ·   {min} … {max}", tr("expected an integer")),
            Decimal(kind) => format!(
                "{}   ·   {kind}   ·   {}  1.25",
                tr("Invalid value"),
                tr("Example")
            ),
            StringLength => tr("Shorten the text to fit the NBT string limit.").to_owned(),
        };
        return format!("{hint}\n{error:#}");
    }
    // A matching delimiter gives a more specific correction than a nested
    // SNBT syntax failure. Keep the detailed parser error in the dialog.
    if let Some(issue) = error.downcast_ref::<InvalidAssignment>()
        && matches!(
            issue.problem,
            Problem::Missing(_) | Problem::Extra(_) | Problem::Mismatch { .. }
        )
    {
        return format!("{}\n{error:#}", assignment_hint(issue));
    }
    if let Some(input) = error.downcast_ref::<mca_selector::tags::TagInputError>() {
        use mca_selector::tags::TagInputError::*;
        let hint = match input {
            TooLarge => "Keep the SNBT value within 1 MiB.",
            Unbalanced => "Check the brackets and use at most 64 levels of nesting.",
            Incomplete => "Close any open quotes or brackets in the SNBT value.",
            Syntax => "Check the SNBT syntax. See Details for the parser error.",
            TooDeep => "Keep the full tag tree within 96 levels.",
            MixedList => "Use the same tag type for every item in the list.",
            Name => "Enter a tag name that is not already in use.",
            Lossy => "This edit could discard tag data. See Details.",
        };
        return format!("{}\n{error:#}", tr(hint));
    }
    if let Some(problem) = error.downcast_ref::<mca_selector::tags::TagMoveError>() {
        use mca_selector::tags::TagMoveError::*;
        let hint = match problem {
            ArrayEntry => "Reorder array values within their array.",
            Destination => "Drop the tag onto a Compound or List tag.",
            Duplicate(_) => "Rename the tag before moving it. That name is already in use.",
        };
        return format!("{}\n{error:#}", tr(hint));
    }
    if let Some(problem) = error.downcast_ref::<SyntaxProblem>() {
        let hint = syntax_hint(problem);
        let details = format!("{error:#}");
        return if hint == details {
            details
        } else {
            format!("{hint}\n{details}")
        };
    }
    if let Some(problem) = error.downcast_ref::<FilterInput>() {
        return format!("{}\n{error:#}", filter_hint(problem));
    }
    if let Some(range) = error.downcast_ref::<mca_selector::query::FilterRange>() {
        let hint = if range.min == 0 {
            tr("Enter a whole number from 0 to {max}").replace("{max}", &range.max.to_string())
        } else {
            format!(
                "{}   ·   {} … {}",
                tr("expected an integer"),
                range.min,
                range.max
            )
        };
        return format!("{hint}\n{error:#}");
    }
    if let Some(problem) = error.downcast_ref::<mca_selector::query::UnknownFilterName>() {
        let hint = if problem.is_status() {
            "Choose a generation stage or quote a literal name like 'mod:phase'."
        } else {
            "Check the name or use single quotes for a literal like 'mod:rock'."
        };
        return format!("{}\n{error:#}", tr(hint));
    }
    if let Some(conflict) = error.downcast_ref::<mca_selector::changes::VersionConflict>() {
        let hint = tr(conflict.message());
        let details = format!("{error:#}");
        return if hint == details {
            details
        } else {
            format!("{hint}\n{details}")
        };
    }
    if let Some(problem) = error.downcast_ref::<mca_selector::changes::FieldError>() {
        use mca_selector::changes::FieldError::*;
        let hint = match problem {
            BiomeInput(_) => "Check the biome name or numeric ID.",
            StatusInput(_) => "Choose a generation stage or quote a literal name like 'mod:phase'.",
            BiomeVersion(_) => "Choose a biome supported by this chunk’s version.",
            StatusVersion(_) => "Choose a generation stage supported by this chunk’s version.",
        };
        return format!("{}\n{error:#}", tr(hint));
    }
    if let Some(DuplicateField(name)) = error.downcast_ref::<DuplicateField>() {
        let hint = tr("Use {field} only once.").replace("{field}", name);
        return format!("{hint}\n{error:#}");
    }
    if let Some(issue) = error.downcast_ref::<mca_selector::changes::BlockPropertyError>() {
        let hint = property_hint(&issue.problem, &issue.key);
        return format!("{hint}\n{error:#}");
    }
    if let Some(issue) = error.downcast_ref::<InvalidAssignment>() {
        return format!("{}\n{error:#}", assignment_hint(issue));
    }
    if let Some(problem) = error.downcast_ref::<mca_selector::changes::NumericBlockError>() {
        use mca_selector::changes::NumericBlockError::*;
        let hint = match problem {
            Overlap(_) => "Use one replacement rule per legacy block state.",
            Properties(_) => "Check which properties this numeric block supports.",
            UnknownId(_) => "Choose a replacement block with a numeric ID.",
            Bed => "Recolor only existing beds in 17w15a or later.",
        };
        return format!("{}\n{error:#}", tr(hint));
    }
    if error.is::<mca_selector::changes::PendingGeneration>() {
        return format!(
            "{}\n{error:#}",
            tr("Edit stopped. Check pending generation in this chunk.")
        );
    }
    if let Some(problem) = error.downcast_ref::<mca_selector::changes::BiomeGridError>() {
        use mca_selector::changes::BiomeGridError::*;
        let hint = match problem {
            LastSurface => "Keep at least one non-air block in this chunk.",
            MissingSurface | ConflictingSurface | TerrainOutsideGrid | RowCount => {
                "Could not verify the chunk’s height range."
            }
        };
        return format!("{}\n{error:#}", tr(hint));
    }
    if error.is::<mca_selector::changes::UnknownHeightBlock>() {
        return format!(
            "{}\n{error:#}",
            tr("Height repair stopped. Check the block ID in Details.")
        );
    }
    use mca_selector::world::WorldPathError::*;
    let Some(problem) = error.downcast_ref::<mca_selector::world::WorldPathError>() else {
        return format!("{error:#}");
    };
    let hint = match problem {
        Inaccessible(_) => "Check the world folder path and permissions.",
        NotDirectory(_) | NoRegions(_) | MissingRegionFolder(_) => {
            "Choose a Java Edition world with a region folder."
        }
        InvalidLayer(..) => "Check the folder for this layer.",
        DestinationExists(_) => "Choose a new folder name. This one is already in use.",
        InsideWorld(_) | InsideImport(_) => "Save the copy outside the world folders.",
        Changed(_) => "World files changed. Reload the world.",
    };
    format!("{}\n{error:#}", tr(hint))
}

// The first line can be a complete localized hint. Further lines
// belong to Details and do not mean the hint itself was truncated.
fn status_line(text: &str) -> String {
    let first = text.lines().next().unwrap_or_default();
    let mut brief: String = first.chars().take(256).collect();
    if brief.len() < first.len() {
        brief.push('…');
    }
    brief
}

pub(super) fn message(status: &str, error: bool, cx: &mut Context<Studio>) -> Div {
    let text = tr(status);
    let mut line = row().flex_1().min_w_0();
    if !error {
        return line.child(div().flex_1().min_w_0().truncate().child(text.to_owned()));
    }

    // Windows dialogs and CF_UNICODETEXT use a terminating NUL.
    let full = SharedString::from(text.replace('\0', "␀"));
    let brief = status_line(&full);
    line = line.child(
        div()
            .flex_1()
            .min_w_0()
            .truncate()
            .text_color(rgb(0xffaaaa))
            .child(brief),
    );
    line.child(
        div()
            .id("error-details")
            .flex_none()
            .cursor_pointer()
            .rounded(px(5.))
            .px_2()
            .py_1()
            .bg(rgb(0x462f39))
            .hover(|s| s.bg(rgb(0x603b46)))
            .text_color(rgb(0xffc1c1))
            .font_weight(FontWeight::MEDIUM)
            .child(tr("Details"))
            .on_click(cx.listener(move |_, _, window, cx| {
                show(full.clone(), window, cx);
            })),
    )
}

// System dialogs have limited vertical space. Keep the full text for
// the clipboard and avoid cutting UTF-8 code points in the preview.
fn preview(text: &str) -> Cow<'_, str> {
    let mut lines = 1;
    for (offset, ch) in text.char_indices() {
        if ch == '\n' {
            lines += 1;
        }
        if lines > 14 || offset >= 1200 {
            return Cow::Owned(format!("{}…", &text[..offset]));
        }
    }
    Cow::Borrowed(text)
}

fn show(message: SharedString, window: &mut Window, cx: &mut App) {
    let answer = window.prompt(
        PromptLevel::Warning,
        tr("Error"),
        Some(&preview(&message)),
        &[
            PromptButton::cancel(tr("Back")),
            PromptButton::ok(tr("Copy full message")),
        ],
        cx,
    );
    window
        .spawn(cx, async move |cx| {
            if answer.await == Ok(1) {
                let _ = cx.update(|_, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(message.to_string()));
                });
            }
        })
        .detach();
}

#[cfg(test)]
mod tests {
    use super::*;
    use mca_selector::{fixture, selection::Selection, tags::Document};

    #[test]
    fn property_ranges_keep_the_exact_accepted_spelling() {
        assert_eq!(property_choices(&["1", "2", "3", "4", "5", "6"]), "'1'–'6'");
        for values in [
            ["0", "1", "3", "4", "5", "6"],
            ["1", "2", "3", "3", "4", "5"],
            ["01", "2", "3", "4", "5", "6"],
            ["1", "2", "3", "4", "5", "06"],
            ["down", "up", "north", "south", "east", "west"],
        ] {
            assert_eq!(
                property_choices(&values),
                format!("'{}'", values.join("', '"))
            );
        }
        assert_eq!(
            property_choices(&["1", "2", "3", "4"]),
            "'1', '2', '3', '4'"
        );
    }

    #[test]
    fn chunk_read_hint_keeps_the_original_path_and_cause_in_every_language() -> anyhow::Result<()> {
        use mca_selector::{
            query::Query,
            region::{Writer, encode},
        };

        let tmp = tempfile::tempdir()?;
        let root = tmp.path().join("世界 {chunk}");
        let dir = root.join("region");
        std::fs::create_dir_all(&dir)?;
        let file = dir.join("r.-3.2.mca");
        let mut writer = Writer::create(&file)?;
        writer.push(65, 0, &encode(&[10, 0, 0, 3])?)?;
        writer.finish()?;
        let world = World::open(&root)?;
        let error = Query::parse("xPos < 0")?.run(&world, None).unwrap_err();
        let details = format!("{error:#}");
        assert!(details.contains(&file.display().to_string()));
        assert!(details.contains("truncated NBT"));
        for (index, language) in crate::language::LANGUAGES.iter().enumerate() {
            ui_language::set(index);
            let message = job_error(&error);
            let (hint, cause) = message.split_once('\n').unwrap();
            assert_eq!(cause, details);
            assert!(hint.contains("-95, 66"));
            assert_eq!(
                hint == "Could not read chunk -95, 66.",
                index == 0,
                "{}",
                language.code
            );
            assert_eq!(job_error(&anyhow::Error::msg(details.clone())), details);
        }
        ui_language::set(0);
        Ok(())
    }

    #[test]
    fn details_do_not_truncate_a_complete_status_line() {
        assert_eq!(status_line("設定を確認。\r\nNBT path"), "設定を確認。");
        let line = "界".repeat(256);
        assert_eq!(status_line(&format!("{line}\nMore")), line);
        assert_eq!(status_line(&format!("{line}a\nMore")), format!("{line}…"));
    }

    #[test]
    fn preview_is_bounded_on_long_and_multiline_messages() {
        assert_eq!(preview("読み込み失敗"), "読み込み失敗");
        let line = "界".repeat(1000);
        let short = preview(&line);
        assert!(short.ends_with('…') && short.len() <= 1206);
        assert_eq!(preview(&"a\n".repeat(60)).lines().count(), 14);
    }

    #[test]
    fn field_corrections_keep_parse_details_and_show_valid_assignments() -> anyhow::Result<()> {
        use mca_selector::operations::Changes;
        for source in [
            "DataVersion=bad",
            "Compressino=LZ4",
            "xPos=512",
            "DeleteSections=bad",
            "ReplaceBlocks=sand",
            "FixStatus=yes",
            "InhabitedTime=1 elephant",
            "CustomPOI=oops(",
            "Custom=1,Custom=2",
            "CustomPOI=1,CustomPOI=2",
            "CustomEntities=1,Custom=1,CustomEntities=2",
            "ReplaceBlocks=stone=sand,ReplaceBlocks=sand=stone",
        ] {
            let command = format!("Timestamp=1,{source}");
            let error = fields::parse_for_editor(&command, false)
                .err()
                .expect("invalid field");
            let cli = Changes::parse(&command, false).err().unwrap();
            let raw = format!("{error:#}");
            assert!(raw.ends_with(&format!("{cli:#}")));
            assert_eq!(job_error(&anyhow::Error::msg(raw.clone())), raw);
            let mut english = String::new();
            for (locale, lang) in crate::language::LANGUAGES.iter().enumerate() {
                ui_language::set(locale);
                let display = job_error(&error);
                let (hint, details) = display.split_once('\n').unwrap();
                assert_eq!(details, raw);
                assert!(!hint.contains("{field}"));
                if locale == 0 {
                    english = hint.to_owned();
                } else {
                    assert_ne!(hint, english, "{} {source}", lang.code);
                }
                if source.contains(',') {
                    let field = source.split_once('=').unwrap().0;
                    assert_eq!(hint, tr("Use {field} only once.").replace("{field}", field));
                } else if source.starts_with("Compressino") {
                    assert!(
                        hint.ends_with(
                            &tr("Did you mean {field}?").replace("{field}", "Compression")
                        )
                    );
                } else if source.starts_with("xPos") {
                    assert!(hint.ends_with(tr("Check the field name.")));
                } else {
                    let example = hint.rsplit("   ·   ").next().unwrap();
                    assert_eq!(
                        example.split_once('=').unwrap().0,
                        source.split_once('=').unwrap().0
                    );
                    Changes::parse(example, false)?;
                }
            }
        }
        ui_language::set(0);
        Ok(())
    }

    #[test]
    fn field_delimiters_keep_the_literal_symbols_in_all_languages() {
        for (source, symbols) in [
            ("Biome=\"plains", "\""),
            ("LastUpdate=1]", "]"),
            (r#"ReplaceBlocks="stone={Name:\"dirt\"]""#, "]}"),
        ] {
            let command = format!("Timestamp=1,{source}");
            let error = fields::parse_for_editor(&command, false).err().unwrap();
            let mut english = String::new();
            for (locale, lang) in crate::language::LANGUAGES.iter().enumerate() {
                ui_language::set(locale);
                let display = job_error(&error);
                let (hint, details) = display.split_once('\n').unwrap();
                assert_eq!(details, format!("{error:#}"));
                assert!(hint.starts_with(&format!("{} 2   ·   ", tr("Field"))));
                assert!(symbols.chars().all(|s| hint.contains(s)), "{hint}");
                assert!(
                    !hint.contains("{symbol}")
                        && !hint.contains("{found}")
                        && !hint.contains("{expected}")
                );
                let text = hint.split_once("   ·   ").unwrap().1;
                if locale == 0 {
                    english = text.to_owned();
                } else {
                    assert_ne!(text, english, "{} {source}", lang.code);
                }
            }
        }
        ui_language::set(0);
    }

    #[test]
    fn structural_hints_keep_context_and_never_translate_arbitrary_errors() {
        use mca_selector::query::syntax::Rule;
        let long = "xPos = 0 OR ".repeat(129);
        let deep = format!("{}xPos = 0", "NOT ".repeat(128));
        let cases = [
            ("Script: true", "Edit scripts in text mode."),
            ("xPos=0 AND", "incomplete filter"),
            ("Status = \"full", "unterminated quote"),
            ("(xPos=1", "expected closing parenthesis"),
            (
                "xPos=1 yPos=2",
                "Join conditions with AND or OR, or remove the extra text.",
            ),
            (&long, "Shorten the filter or split it into steps."),
            (&deep, "Use fewer nested conditions."),
        ];
        for (source, key) in cases {
            let err = Rule::parse(source).unwrap_err().context("draft α");
            let raw = format!("{err:#}");
            for (index, language) in crate::language::LANGUAGES.iter().enumerate() {
                ui_language::set(index);
                let hint = tr(key);
                assert_eq!(hint == key, index == 0, "{}", language.code);
                assert_eq!(job_error(&err), format!("{hint}\n{raw}"));
                assert_eq!(job_error(&anyhow::Error::msg(raw.clone())), raw);
                if source == "xPos=1 yPos=2" {
                    assert!(hint.contains("AND") && hint.contains("OR"));
                }
            }
        }
        ui_language::set(0);
        let err = Rule::parse("(xPos=1").unwrap_err();
        assert_eq!(job_error(&err), "expected closing parenthesis");
    }

    #[test]
    fn incomplete_predicates_show_accepted_operators_and_examples_without_opening_files() {
        use mca_selector::query::syntax::Rule;
        for (index, language) in crate::language::LANGUAGES.iter().enumerate() {
            ui_language::set(index);
            for (source, expected) in [
                ("Circle", "Circle   ·   contains  !contains"),
                ("Circle <", "Circle   ·   contains  !contains"),
                ("Selection", "Selection   ·   =  !="),
            ] {
                let err = Rule::parse(source).unwrap_err();
                let hint = tr("Use one of these operators.");
                assert_eq!(
                    job_error(&err),
                    format!("{hint}   ·   {expected}\nincomplete filter")
                );
            }
            for field in FIELDS {
                for &op in field.operators {
                    let prefix = format!("{} {}", field.name, op.label());
                    for suffix in ["", " AND"] {
                        let err = Rule::parse(&format!("{prefix}{suffix}")).unwrap_err();
                        let text = job_error(&err);
                        let (hint, details) = text.split_once('\n').unwrap();
                        assert_eq!(details, err.to_string());
                        let key = "Enter a value after the filter comparison";
                        assert_eq!(tr(key) == key, index == 0, "{}", language.code);
                        assert!(hint.starts_with(tr(key)));
                        let sample = hint.rsplit("   ·   ").next().unwrap();
                        assert!(sample.starts_with(&prefix));
                        let Rule::Check(parsed, actual, value) =
                            Rule::parse(sample).unwrap_or_else(|e| panic!("{sample}: {e}"))
                        else {
                            panic!("expected a single example for {}", field.name);
                        };
                        assert_eq!((parsed, actual), (field, op));
                        assert!(!value.is_empty());
                    }
                }
            }
        }
        ui_language::set(0);
    }

    #[test]
    fn localized_filter_hints_keep_parser_details_and_use_valid_examples() -> anyhow::Result<()> {
        use mca_selector::query::Query;
        assert_eq!(suggested_filter("inhabietdTIME"), Some("InhabitedTime"));
        assert_eq!(suggested_filter("#TileEnitites"), Some("#TileEntities"));
        for name in ["Pos", "x", "世界", "C:/Pos", &"Status".repeat(10_000)] {
            assert_eq!(suggested_filter(name), None);
        }
        for source in [
            "InhabietdTime < 5",
            "Pos = 0",
            "Circle < 12",
            "xPos equals 0",
            "Circle contains 1;2;-1",
            "Rectangle !contains 1;2;3",
            r#"InhabitedTime < "2 minutess""#,
            "LastUpdate > abc",
            "Timestamp = abc",
            "Compression != ZIPP",
        ] {
            let error = Query::parse(source)
                .err()
                .expect("invalid filter")
                .context("Query failed");
            let raw = format!("{error:#}");
            let mut english = String::new();
            for (index, lang) in crate::language::LANGUAGES.iter().enumerate() {
                ui_language::set(index);
                let display = job_error(&error);
                let (hint, details) = display.split_once('\n').unwrap();
                assert_eq!(details, raw);
                assert_eq!(job_error(&anyhow::Error::msg(raw.clone())), raw);
                if index == 0 {
                    english = hint.to_owned();
                } else {
                    assert_ne!(hint, english, "{} {source}", lang.code);
                }
                match source {
                    "InhabietdTime < 5" => {
                        assert!(hint.contains("InhabitedTime") && !hint.contains("{field}"))
                    }
                    "Pos = 0" => assert_eq!(hint, tr("Check the filter name.")),
                    "Circle < 12" => assert!(hint.ends_with("Circle   ·   contains  !contains")),
                    "xPos equals 0" => assert!(hint.ends_with("xPos   ·   =  !=  <  <=  >  >=")),
                    _ => {
                        assert!(hint.starts_with(tr("Invalid value")));
                        let example = hint.rsplit("   ·   ").next().unwrap();
                        assert_eq!(
                            source.split_whitespace().take(2).collect::<Vec<_>>(),
                            example.split_whitespace().take(2).collect::<Vec<_>>()
                        );
                        Query::parse(example)?;
                    }
                }
            }
        }
        ui_language::set(0);
        Ok(())
    }

    #[test]
    fn filter_hints_preserve_literal_names_and_raw_diagnostics() {
        use mca_selector::query::Query;
        for (index, lang) in crate::language::LANGUAGES.iter().enumerate() {
            ui_language::set(index);
            for source in [
                "Status != )",
                r#"Status != "full,empty""#,
                "Status !=",
                "(Status = full",
                "Status = \"full",
            ] {
                let error = Query::parse(source).err().unwrap();
                let display = job_error(&error);
                if source.contains(',') {
                    assert!(tr(&display).contains("Status != full AND Status != empty"));
                    assert_eq!(
                        tr(&display) == display,
                        index == 0,
                        "{} {display}",
                        lang.code
                    );
                    continue;
                }
                let raw = error.to_string();
                let hint = display.lines().next().unwrap();
                let key = if source.starts_with("Status !=") {
                    assert!(hint.ends_with("Status != full"));
                    "Enter a value after the filter comparison"
                } else {
                    raw.as_str()
                };
                assert!(hint.starts_with(tr(key)));
                assert_eq!(tr(key) == key, index == 0, "{} {key}", lang.code);
                if hint != raw {
                    assert_eq!(display, format!("{hint}\n{raw}"));
                }
            }
            let error = Query::parse("Status != minecraft:ful").err().unwrap();
            let display = job_error(&error);
            let (hint, raw) = display.split_once('\n').unwrap();
            assert!(hint.contains("'mod:phase'"), "{} {hint}", lang.code);
            assert_eq!(hint.starts_with("Choose a generation stage"), index == 0);
            assert_eq!(raw, error.to_string());
            assert!(raw.contains("minecraft:ful"));
            let error = Query::parse("Palette !contains minecraft:stoen")
                .err()
                .unwrap();
            let display = job_error(&error);
            let (hint, raw) = display.split_once('\n').unwrap();
            assert!(hint.contains("'mod:rock'"), "{} {hint}", lang.code);
            assert_eq!(hint.starts_with("Check the name"), index == 0);
            assert_eq!(raw, error.to_string());
            assert!(raw.contains("minecraft:stoen"));
            for (expr, bounds) in [
                ("Border != 10", &["0", "9"][..]),
                ("#Entities != -1", &["0", "2147483647"]),
                ("xPos != 2147483648", &["-2147483648", "2147483647"]),
            ] {
                let err = Query::parse(expr).err().unwrap();
                let text = job_error(&err);
                let (hint, raw) = text.split_once('\n').unwrap();
                assert!(
                    bounds.iter().all(|n| hint.contains(n)),
                    "{} {hint}",
                    lang.code
                );
                assert!(!hint.contains("{max}"));
                assert_eq!(raw, err.to_string());
            }
        }
        ui_language::set(0);
    }

    #[test]
    fn rejected_moves_keep_literal_tag_names_and_translate_the_advice() {
        use crate::language::LANGUAGES;
        use mca_selector::tags::TagMoveError::*;
        for (index, lang) in LANGUAGES.iter().enumerate() {
            ui_language::set(index);
            for problem in [
                ArrayEntry,
                Destination,
                Duplicate("世界 {tag}\nSave".into()),
            ] {
                let error = anyhow::Error::new(problem);
                let display = job_error(&error);
                let (hint, details) = display.split_once('\n').unwrap();
                assert_eq!(details, error.to_string());
                assert!(!hint.contains("世界"));
                ui_language::set(0);
                assert_eq!(display == job_error(&error), index == 0, "{}", lang.code);
                ui_language::set(index);
            }
            for key in [
                "The tags changed. Drag the row again.",
                "Row no longer available",
                "Select a container to open",
                "Open a compound first",
                "Open a long array first",
            ] {
                assert_eq!(tr(key) == key, index == 0, "{} {key}", lang.code);
            }
        }
        ui_language::set(0);
    }

    #[test]
    fn tag_hints_keep_diagnostics_in_every_language() {
        use crate::language::LANGUAGES;
        use mca_selector::tags::TagInputError::*;

        for (index, lang) in LANGUAGES.iter().enumerate() {
            ui_language::set(index);
            let mut hints = std::collections::HashSet::new();
            for (problem, token) in [
                (TooLarge, "1 MiB"),
                (Unbalanced, "64"),
                (Incomplete, "SNBT"),
                (Syntax, tr("Details")),
                (TooDeep, "96"),
                (MixedList, ""),
                (Name, ""),
                (Lossy, ""),
            ] {
                let error = anyhow::Error::new(problem).context("世界 {tag} · Save CSV");
                let display = job_error(&error);
                let (hint, details) = display.split_once('\n').unwrap();
                assert_eq!(details, format!("{error:#}"));
                assert!(hint.contains(token), "{} {hint}", lang.code);
                assert!(hints.insert(hint.to_owned()));
                ui_language::set(0);
                let english = job_error(&error);
                assert_eq!(display == english, index == 0, "{} {hint}", lang.code);
                ui_language::set(index);
            }
            let plain = anyhow::anyhow!("invalid SNBT");
            assert_eq!(job_error(&plain), plain.to_string());
        }
        ui_language::set(0);
    }

    #[test]
    fn version_conflicts_preserve_command_details_across_script_boundaries() {
        use mca_selector::changes::{Changes, fields};

        for (command, message) in [
            ("DataVersion=4317,ForceBlend=1", fields::BLEND_CONFLICT),
            (
                "ForceBlend=1,Custom=1,DataVersion=4317,ForceBlend=0",
                fields::BLEND_CONFLICT,
            ),
            ("Status=full,DataVersion=3465", fields::STATUS_CONFLICT),
            (
                "FixStatus=1,Custom=1,DataVersion=3465,FixStatus=0",
                fields::STATUS_CONFLICT,
            ),
        ] {
            let error = Changes::parse(command, false)
                .err()
                .expect("conflicting fields");
            assert_eq!(error.to_string(), message);
            let contextual = Changes::parse(command, false)
                .err()
                .unwrap()
                .context("世界 / region");
            let details = format!("{contextual:#}");
            for (index, lang) in crate::language::LANGUAGES.iter().enumerate() {
                ui_language::set(index);
                let hint = tr(message);
                assert_eq!(hint == message, index == 0, "{}", lang.code);
                if index == 0 {
                    assert_eq!(job_error(&error), message);
                } else {
                    assert_eq!(job_error(&error), format!("{hint}\n{message}"));
                }
                assert_eq!(job_error(&contextual), format!("{hint}\n{details}"));
                assert_eq!(job_error(&anyhow::Error::msg(details.clone())), details);
            }
        }
        ui_language::set(0);
    }

    #[test]
    fn field_hints_keep_the_value_and_version_in_every_language() -> anyhow::Result<()> {
        use mca_selector::{
            changes::Changes,
            operations::{Edit, apply},
        };
        let dir = tempfile::tempdir()?;
        let input = dir.path().join("世界");
        let output = dir.path().join("edited");
        fixture::generate(&input, 1, false)?;
        let world = World::open(&input)?;
        let region = input.join("region/r.0.0.mca");
        let original = std::fs::read(&region)?;
        let mut selection = Selection::default();
        selection.set(0, 0, true);
        for (command, hint, version) in [
            ("Biome=swmap", "Check the biome name or numeric ID.", false),
            (
                "Status=ful",
                "Choose a generation stage or quote a literal name like 'mod:phase'.",
                false,
            ),
            (
                "Biome=pale_garden",
                "Choose a biome supported by this chunk’s version.",
                true,
            ),
            (
                "Status=noise_biomes",
                "Choose a generation stage supported by this chunk’s version.",
                true,
            ),
        ] {
            let error = if version {
                let change = Changes::parse(command, false)?;
                apply(&world, &selection, Edit::Change(&change), &output).unwrap_err()
            } else {
                Changes::parse(command, false).err().unwrap()
            };
            let raw = format!("{error:#}");
            assert!(raw.contains(command.split_once('=').unwrap().1), "{raw}");
            assert_eq!(raw.contains("3465"), version, "{raw}");
            for (index, lang) in crate::language::LANGUAGES.iter().enumerate() {
                ui_language::set(index);
                assert_eq!(
                    job_error(&error),
                    format!("{}\n{raw}", tr(hint)),
                    "{}",
                    lang.code
                );
                assert_eq!(tr(hint) == hint, index == 0, "{}", lang.code);
                assert_eq!(job_error(&anyhow::Error::msg(raw.clone())), raw);
            }
            ui_language::set(0);
            assert!(!output.exists());
        }
        assert_eq!(std::fs::read(region)?, original);
        Ok(())
    }

    #[test]
    fn numeric_block_hints_keep_rule_names_and_chunk_coordinates() {
        use mca_selector::changes::NumericBlockError::*;
        for (problem, key) in [
            (
                Overlap(["minecraft:oak_planks".into(), "minecraft:planks".into()]),
                "Use one replacement rule per legacy block state.",
            ),
            (
                Properties("minecraft:rail".into()),
                "Check which properties this numeric block supports.",
            ),
            (
                UnknownId("mod:blue_ore".into()),
                "Choose a replacement block with a numeric ID.",
            ),
            (Bed, "Recolor only existing beds in 17w15a or later."),
        ] {
            let error = anyhow::Error::new(problem).context("Editing chunk -4, 8");
            let details = format!("{error:#}");
            for (index, lang) in crate::language::LANGUAGES.iter().enumerate() {
                ui_language::set(index);
                assert_eq!(tr(key) == key, index == 0, "{}", lang.code);
                assert_eq!(job_error(&error), format!("{}\n{details}", tr(key)));
                assert_eq!(job_error(&anyhow::Error::msg(details.clone())), details);
            }
            ui_language::set(0);
        }
    }

    #[test]
    fn generation_hints_keep_the_chunk_and_stage_in_every_language() {
        let error = anyhow::anyhow!("Unknown generation stage \"mod:terrain\"")
            .context(mca_selector::changes::PendingGeneration)
            .context("Editing chunk -2, 3");
        let label = "Edit stopped. Check pending generation in this chunk.";
        for (index, lang) in crate::language::LANGUAGES.iter().enumerate() {
            ui_language::set(index);
            let display = job_error(&error);
            let (hint, details) = display.split_once('\n').unwrap();
            assert_eq!(hint, tr(label));
            assert_eq!(hint == label, index == 0, "{}", lang.code);
            assert_eq!(details, format!("{error:#}"));
            assert_eq!(job_error(&anyhow::anyhow!(details.to_owned())), details);
        }
        ui_language::set(0);
    }

    #[test]
    fn grid_errors_explain_when_to_keep_a_block_and_preserve_the_cause() -> anyhow::Result<()> {
        use fastnbt::{IntArray, LongArray, nbt};
        use mca_selector::{
            changes::{BiomeGridError, BiomeGridError::*},
            operations::{Changes, Edit, apply},
            region::{Writer, encode},
        };

        for problem in [
            MissingSurface,
            ConflictingSurface,
            TerrainOutsideGrid,
            RowCount,
            LastSurface,
        ] {
            let dir = tempfile::tempdir()?;
            let input = dir.path().join("世界");
            let output = dir.path().join("edited");
            let region = input.join("region/r.-1.0.mca");
            std::fs::create_dir_all(input.join("region"))?;
            // Y=111 above a base of 64 gives 48 in a nine-bit heightmap.
            let mut words = vec![0i64; 37];
            for i in 0..256 {
                words[i / 7] |= 48 << (9 * (i % 7));
            }
            if problem == ConflictingSurface {
                words[36] ^= 1 << 27;
            }
            let maps = if problem == MissingSurface {
                nbt!({"OCEAN_FLOOR":LongArray::new(words)})
            } else {
                nbt!({"WORLD_SURFACE":LongArray::new(words)})
            };
            let stone = |y: i8| nbt!({"Y":y,"Palette":[{"Name":"minecraft:stone"}]});
            let mut sections = vec![stone(6)];
            if problem == TerrainOutsideGrid {
                sections.push(stone(3));
            }
            let rows = if problem == RowCount { 15 } else { 16 };
            let chunk = nbt!({"DataVersion":2730,"Level":{
                "xPos":-1,"zPos":0,"Biomes":IntArray::new(vec![1;1024]),
                "Sections":sections,"Heightmaps":maps,
                "PostProcessing":vec![nbt!([]);rows]
            }});
            let mut writer = Writer::create(&region)?;
            writer.push(31, 42, &encode(&fastnbt::to_bytes(&chunk)?)?)?;
            writer.finish()?;
            let original = std::fs::read(&region)?;
            let world = World::open(&input)?;
            let mut selected = Selection::default();
            selected.set(-1, 0, true);
            let action = if problem == LastSurface {
                "DeleteSections=6"
            } else {
                "FixHeightmaps=true"
            };
            let change = Changes::parse(action, false)?;
            let error = apply(&world, &selected, Edit::Change(&change), &output).unwrap_err();
            assert_eq!(
                error.downcast_ref::<BiomeGridError>(),
                Some(&problem),
                "{error:#}"
            );
            assert!(!output.exists());
            assert_eq!(std::fs::read(&region)?, original);
            let error = error.context(input.display().to_string());
            let bounds = "Could not verify the chunk’s height range.";
            let keep = "Keep at least one non-air block in this chunk.";
            let label = if problem == LastSurface { keep } else { bounds };
            for (index, lang) in crate::language::LANGUAGES.iter().enumerate() {
                ui_language::set(index);
                assert_ne!(tr(bounds), tr(keep), "{}", lang.code);
                let display = job_error(&error);
                let (hint, details) = display.split_once('\n').unwrap();
                assert_eq!(hint, tr(label));
                assert_eq!(hint == label, index == 0, "{}", lang.code);
                assert_eq!(details, format!("{error:#}"));
                assert!(
                    details.contains("r.-1.0.mca") && details.contains("世界"),
                    "{details}"
                );
                assert_eq!(job_error(&anyhow::Error::msg(details.to_owned())), details);
            }
            ui_language::set(0);
        }
        Ok(())
    }

    #[test]
    fn height_errors_keep_the_block_id_and_chunk_in_every_language() {
        use mca_selector::changes::UnknownHeightBlock::{Named, Numeric};

        let label = "Height repair stopped. Check the block ID in Details.";
        for (index, lang) in crate::language::LANGUAGES.iter().enumerate() {
            ui_language::set(index);
            for problem in [Numeric(253), Named("minecraft:future_ore".into())] {
                let error = anyhow::Error::new(problem)
                    .context("Repairing heightmaps in chunk (-1, 0)")
                    .context("region/r.-1.0.mca");
                let display = job_error(&error);
                let (hint, details) = display.split_once('\n').unwrap();
                assert_eq!(hint, tr(label));
                assert_eq!(hint == label, index == 0, "{}", lang.code);
                assert!(hint.contains(tr("Details")), "{} {hint}", lang.code);
                assert_eq!(details, format!("{error:#}"));
                let raw = anyhow::Error::msg(details.to_owned());
                assert_eq!(job_error(&raw), details);
            }
        }
        ui_language::set(0);
    }

    #[test]
    fn world_errors_keep_paths_and_nested_causes_in_every_language() -> anyhow::Result<()> {
        use crate::language::LANGUAGES;
        use mca_selector::{
            operations::{Edit, apply},
            world::Overrides,
        };
        use std::fs;

        let tmp = tempfile::tempdir()?;
        let base = tmp.path().join("世界 {count} — Save CSV");
        let source = tmp.path().join("Import 地図");
        let vacant = tmp.path().join("No region");
        let missing = tmp.path().join("Unknown {path}");
        let file = tmp.path().join("level.dat");
        fs::create_dir(&vacant)?;
        fs::write(&file, b"untouched")?;
        for root in [&base, &source] {
            fs::create_dir_all(root.join("region"))?;
        }
        let world = World::open(&base)?;
        let other = World::open(&source)?;
        let selected = Selection::default();
        let save = |path: &std::path::Path| apply(&world, &selected, Edit::Compact, path);
        let import = |path: &std::path::Path| {
            apply(
                &world,
                &selected,
                Edit::Import {
                    source: &other,
                    overwrite: false,
                },
                path,
            )
        };
        let nested = base.join("copy");
        let incoming = source.join("copy");
        let output = tmp.path().join("copy");
        let layers = Overrides {
            poi: Some(&missing),
            ..Default::default()
        };
        let mut errors = vec![
            (
                World::open(&missing).err().unwrap(),
                "Check the world folder path and permissions.",
                &missing,
            ),
            (
                World::open(&vacant).err().unwrap(),
                "Choose a Java Edition world with a region folder.",
                &vacant,
            ),
            (
                World::open(&file).err().unwrap(),
                "Choose a Java Edition world with a region folder.",
                &file,
            ),
            (
                World::open_layers(&base, None, layers).err().unwrap(),
                "Check the folder for this layer.",
                &missing,
            ),
            (
                save(&file).unwrap_err(),
                "Choose a new folder name. This one is already in use.",
                &file,
            ),
            (
                save(&nested).unwrap_err(),
                "Save the copy outside the world folders.",
                &nested,
            ),
            (
                import(&incoming).unwrap_err(),
                "Save the copy outside the world folders.",
                &incoming,
            ),
        ];
        fs::write(source.join("level.dat"), b"metadata changed")?;
        let stale = import(&output).unwrap_err();
        assert!(format!("{stale:#}").starts_with("Checking import source"));
        errors.push((stale, "World files changed. Reload the world.", &source));
        assert!(!output.exists() && !nested.exists() && !incoming.exists());
        assert_eq!(fs::read(&file)?, b"untouched");

        for (i, lang) in LANGUAGES.iter().enumerate() {
            ui_language::set(i);
            for (error, label, path) in &errors {
                let display = job_error(error);
                let (hint, details) = display.split_once('\n').unwrap();
                assert_eq!(hint, tr(label));
                assert_eq!(hint == *label, i == 0, "{} {label}", lang.code);
                assert_eq!(details, format!("{error:#}"));
                assert!(details.contains(&path.display().to_string()), "{details}");
            }
            for key in [
                "Drop files from a single world directory",
                "Drop a Java world, its region directory or terrain region files",
                "The world paths changed. Reopen this world.",
                "Choose a new file for the screenshot",
                "Could not render the map screenshot",
                "Map size changed. Wait for the next frame and try again.",
            ] {
                assert_eq!(tr(key) == key, i == 0, "{} {key}", lang.code);
            }
            // An arbitrary script can produce text that resembles a path error.
            let raw = anyhow::anyhow!("No Java region data found in {name}", name = file.display());
            assert_eq!(job_error(&raw), raw.to_string());
        }
        ui_language::set(0);
        Ok(())
    }

    #[gpui::test]
    fn details_keep_the_displayed_error_and_copy_only_on_request(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("world");
        fixture::generate(&path, 1, false).unwrap();
        let world = World::open(&path).unwrap();
        let mut selection = Selection::default();
        selection.set(0, 0, true);
        let doc = Document::open(&world, &selection).unwrap();
        let (view, cx) = cx.add_window_view(|window, cx| {
            let mut studio = Studio::empty(None, window, cx);
            // Keep the deterministic GPUI test executor on its own thread.
            // The coverage map uses no external terrain workers.
            studio.camera.scale = viewport::TERRAIN_SCALE / 2.;
            studio.world = Some(Arc::new(world));
            studio.error = true;
            studio.status = "Select exactly two existing chunks to swap".into();
            studio
        });
        cx.update(|_, cx| cx.write_to_clipboard(ClipboardItem::new_string("previous".into())));
        cx.run_until_parked();
        // The map footer places Details immediately to the left of Help.
        let size = cx.update(|window, _| window.viewport_size());
        cx.simulate_click(
            point(size.width - px(88.), size.height - px(17.)),
            Default::default(),
        );
        let (title, msg) = cx.pending_prompt().unwrap();
        assert_eq!(title, "Error");
        assert_eq!(msg, "Select exactly two existing chunks to swap");
        cx.simulate_prompt_answer("Back");
        cx.run_until_parked();
        let clipboard = |cx: &mut VisualTestContext| {
            cx.update(|_, cx| cx.read_from_clipboard().unwrap().text().unwrap())
        };
        assert_eq!(clipboard(cx), "previous");

        let text = format!("NBT / 世界\n{}\nend", "🌍".repeat(500));
        view.update(cx, |s, cx| {
            s.inspector = Some(Editor::new(doc));
            s.status.clone_from(&text);
            cx.notify();
        });
        cx.run_until_parked();
        // The NBT footer has no Help button.
        let details = point(size.width - px(42.), size.height - px(18.));
        cx.simulate_click(details, Default::default());
        assert_eq!(cx.pending_prompt().unwrap().1, preview(&text));
        view.update(cx, |s, cx| {
            s.status = "Ready".into();
            s.error = false;
            cx.notify();
        });
        cx.simulate_prompt_answer("Copy full message");
        cx.run_until_parked();
        assert_eq!(clipboard(cx), text);
        cx.simulate_click(details, Default::default());
        assert!(cx.pending_prompt().is_none());
        view.read_with(cx, |s, _| {
            assert_eq!(s.status, "Ready");
            assert!(!s.inspector.as_ref().unwrap().dirty());
        });
    }
}
