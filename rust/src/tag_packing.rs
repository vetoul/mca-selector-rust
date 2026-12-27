//! Validate packed edits and show the raw bits that the active selection can change.
use super::*;

pub(super) fn packing(width: &str, overlap: bool) -> Result<Packing> {
    let bits = width
        .trim()
        .parse()
        .map_err(|_| anyhow::anyhow!("Enter a width between 1 and 64"))?;
    Packing::new(bits, overlap)
}

pub(super) fn packed_value(layout: Packing, width: &str, text: &str) -> Result<u64> {
    ensure!(
        packing(width, layout.overlap())? == layout,
        "Apply the new bit width first"
    );
    layout.parse(text).map_err(|_| {
        anyhow::anyhow!(
            tr("Enter a whole number from 0 to {max}")
                .replace("{max}", &layout.max_value().to_string())
        )
    })
}

const PACKED_SCOPE: &str = "Only bits in the selected fields can change.";

pub(super) fn bit_count(n: usize) -> String {
    if n == 1 {
        tr("1 bit").to_owned()
    } else {
        format!("{} {}", formatted(n as u64), tr("bits"))
    }
}

// Keep the low bit at the right, as in the table's binary values. Each
// highlighted interval represents one part of the same packed field.
fn word_span(word: usize, start: usize, end: usize) -> Div {
    let label = if end == start + 1 {
        tr("Bit {n}").replace("{n}", &start.to_string())
    } else {
        tr("Bits {range}").replace("{range}", &format!("{start}–{}", end - 1))
    };
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(
            row()
                .justify_between()
                .child(format!("{} [{word}]", tr("Raw")))
                .child(div().text_color(rgb(ACCENT)).child(label)),
        )
        .child(
            div()
                .flex()
                .h(px(5.))
                .rounded_sm()
                .bg(rgb(EDGE))
                .overflow_hidden()
                .child(div().w(relative((64 - end) as f32 / 64.0)))
                .child(
                    div()
                        .h_full()
                        .w(relative((end - start) as f32 / 64.0))
                        .bg(rgb(ACCENT)),
                ),
        )
}

pub(super) fn packed_scope(layout: Packing, words: &[i64], rows: &array::Rows) -> Div {
    let mut scope = div()
        .flex()
        .flex_col()
        .gap_1()
        .text_size(px(12.))
        .text_color(rgb(MUTED));
    if rows.count == 0 {
        return scope.child(tr("Select a field"));
    }
    if rows.count == 1 {
        let Ok(range) = layout.bit_range(words, rows.ranges[0].start) else {
            return scope.child(tr("Select a field"));
        };
        let word = range.start / 64;
        let end = range.end - word * 64;
        scope = scope.child(word_span(word, range.start % 64, end.min(64)));
        if end > 64 {
            scope = scope.child(word_span(word + 1, 0, end - 64));
        }
    } else {
        // A large selection may span millions of fields and many disjoint
        // ranges. The fields never share bits, even in the Overlap layout.
        scope = scope.child(div().text_color(rgb(ACCENT)).child(format!(
            "{} × {} = {}",
            formatted(rows.count as u64),
            layout.bits(),
            bit_count(rows.count * layout.bits())
        )));
    }
    scope.child(tr(PACKED_SCOPE))
}

#[cfg(test)]
mod tests {
    #[test]
    fn packed_edit_scope_is_available_in_every_language() {
        use super::{PACKED_SCOPE, bit_count, tr, ui_language};
        for (i, lang) in crate::language::LANGUAGES.iter().enumerate() {
            ui_language::set(i);
            let text = tr(PACKED_SCOPE);
            assert_eq!(text == PACKED_SCOPE, i == 0, "{}", lang.code);
            assert!(!text.is_empty() && !text.contains('{'));
            assert!(bit_count(1).starts_with('1'));
            assert!(bit_count(64).starts_with("64"));
            assert!(tr("Bit {n}").contains("{n}"));
            assert!(tr("Bits {range}").contains("{range}"));
        }
        ui_language::set(0);
        assert_eq!(bit_count(1), "1 bit");
        assert_eq!(bit_count(2), "2 bits");
    }

    #[test]
    fn packed_input_limits_are_localized_and_exact() -> anyhow::Result<()> {
        use super::{Packing, packed_value, tr, ui_language};
        for (i, lang) in crate::language::LANGUAGES.iter().enumerate() {
            ui_language::set(i);
            for (bits, overlap) in [(1, false), (5, true), (64, true)] {
                let layout = Packing::new(bits, overlap)?;
                let width = bits.to_string();
                let max = layout.max_value().to_string();
                assert_eq!(packed_value(layout, &width, &max)?, layout.max_value());
                for invalid in ["", "-1", "0xFF", "18446744073709551616"] {
                    let message = packed_value(layout, &width, invalid)
                        .unwrap_err()
                        .to_string();
                    assert!(
                        message.contains(&max) && !message.contains('{'),
                        "{} {message}",
                        lang.code
                    );
                    assert_eq!(message.starts_with("Enter a whole number"), i == 0);
                }
                for bad in ["0", "65", "?"] {
                    assert_eq!(
                        packed_value(layout, bad, "0").unwrap_err().to_string(),
                        "Enter a width between 1 and 64"
                    );
                }
                let pending = packed_value(layout, "2", "0").unwrap_err().to_string();
                assert_eq!(tr(&pending) == "Apply the new bit width first", i == 0);
            }
        }
        ui_language::set(0);
        Ok(())
    }
}
