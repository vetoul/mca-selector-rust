//! Number formatting for read-only labels. Keep editable values and
//! clipboard contents in the syntax accepted by the query and NBT parsers.
use super::{Camera, ui_language};
use crate::language::LANGUAGES;
use std::fmt::Write;

fn locale() -> &'static str {
    LANGUAGES[ui_language::current()].code
}

pub(super) fn formatted(n: u64) -> String {
    let group = match locale() {
        "de_DE" | "nl_NL" | "it_IT" | "pt_BR" | "tr_TR" | "es_ES" => '.',
        "en_GB" | "ja_JP" | "ko_KR" | "zh_CN" | "zh_TW" => ',',
        "fr_FR" => '\u{202f}',
        _ => '\u{a0}',
    };
    let text = n.to_string();
    let mut out = String::with_capacity(text.len() + text.len() / 3 * group.len_utf8());
    for (i, c) in text.chars().enumerate() {
        if i > 0 && (text.len() - i).is_multiple_of(3) {
            out.push(group);
        }
        out.push(c);
    }
    out
}

fn percent(prefix: &str, p: f64, digits: usize) -> String {
    let code = locale();
    let mut out = String::with_capacity(16);
    out.push_str(prefix);
    if code == "tr_TR" {
        out.push('%');
    }
    write!(out, "{p:.digits$}").unwrap();
    if digits != 0
        && !matches!(code, "en_GB" | "ja_JP" | "ko_KR" | "zh_CN" | "zh_TW")
        && let Some(dot) = out.find('.')
    {
        out.replace_range(dot..=dot, ",");
    }
    match code {
        "tr_TR" => {}
        "cs_CZ" | "de_DE" | "es_ES" | "fr_FR" | "ru_RU" | "sv_SE" => out.push_str("\u{a0}%"),
        _ => out.push('%'),
    }
    out
}

/// Reserve the endpoints for genuinely empty and complete selections.
/// Compare counts directly before conversion to avoid losing the last slot.
pub(super) fn selected(count: u64, total: u64) -> String {
    if total == 0 || count == 0 {
        return percent("", 0., 1);
    }
    if count == total {
        return percent("", 100., 1);
    }
    let p = 100. * count as f64 / total as f64;
    if p < 0.1 {
        percent("<", 0.1, 1)
    } else if p > 99.9 {
        percent(">", 99.9, 1)
    } else {
        percent("", p, 1)
    }
}

impl Camera {
    pub(crate) fn percentage(self) -> String {
        let p = self.scale * 100. / 16.;
        match p {
            ..0.01 => percent("<", 0.01, 2),
            ..0.1 => percent("", p, 2),
            ..1. => percent("", p, 1),
            _ => percent("", p, 0),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rounded_labels_never_hide_one_missing_or_selected_chunk() {
        for total in [4_194_304, u64::MAX] {
            assert_eq!(selected(0, total), "0.0%");
            assert_eq!(selected(1, total), "<0.1%");
            assert_eq!(selected(total - 1, total), ">99.9%");
            assert_eq!(selected(total, total), "100.0%");
        }
        assert_eq!(selected(0, 0), "0.0%");
        assert_eq!(selected(1, 1000), "0.1%");
        assert_eq!(selected(999, 1000), "99.9%");
    }

    #[test]
    fn locale_applies_to_counts_selection_and_zoom() {
        let mut camera = Camera {
            scale: 0.08,
            ..Default::default()
        };
        // Reference values for 123456 and 0.125 from JDK 24 NumberFormat.
        let cases = [
            ("en_GB", "123,456", "12.5%", "0.5%"),
            ("cs_CZ", "123\u{a0}456", "12,5\u{a0}%", "0,5\u{a0}%"),
            ("de_DE", "123.456", "12,5\u{a0}%", "0,5\u{a0}%"),
            ("es_ES", "123.456", "12,5\u{a0}%", "0,5\u{a0}%"),
            ("fr_FR", "123\u{202f}456", "12,5\u{a0}%", "0,5\u{a0}%"),
            ("hu_HU", "123\u{a0}456", "12,5%", "0,5%"),
            ("it_IT", "123.456", "12,5%", "0,5%"),
            ("ja_JP", "123,456", "12.5%", "0.5%"),
            ("ko_KR", "123,456", "12.5%", "0.5%"),
            ("nl_NL", "123.456", "12,5%", "0,5%"),
            ("pl_PL", "123\u{a0}456", "12,5%", "0,5%"),
            ("pt_BR", "123.456", "12,5%", "0,5%"),
            ("pt_PT", "123\u{a0}456", "12,5%", "0,5%"),
            ("ru_RU", "123\u{a0}456", "12,5\u{a0}%", "0,5\u{a0}%"),
            ("sv_SE", "123\u{a0}456", "12,5\u{a0}%", "0,5\u{a0}%"),
            ("tr_TR", "123.456", "%12,5", "%0,5"),
            ("uk_UA", "123\u{a0}456", "12,5%", "0,5%"),
            ("zh_CN", "123,456", "12.5%", "0.5%"),
            ("zh_TW", "123,456", "12.5%", "0.5%"),
        ];
        assert_eq!(cases.len(), LANGUAGES.len());
        for (code, count, selection, zoom) in cases {
            ui_language::set(crate::language::index(code).unwrap());
            assert_eq!(formatted(123456), count);
            assert_eq!(selected(1, 8), selection);
            assert_eq!(camera.percentage(), zoom);
        }
        ui_language::set(0);
        camera.scale = 16.;
        assert_eq!(camera.percentage(), "100%");
    }
}
