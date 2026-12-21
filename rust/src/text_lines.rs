//! Line navigation keeps offsets in the original UTF-8 text, including
//! Windows newlines. Only the lines around the caret are shaped by GPUI.
use std::ops::Range;
use unicode_segmentation::UnicodeSegmentation;

const ROWS: usize = 6;

pub(super) fn current(text: &str, at: usize) -> Range<usize> {
    // A native range may land between the two bytes of CRLF.
    let at = if text[..at].ends_with('\r') && text[at..].starts_with('\n') {
        at - 1
    } else {
        at
    };
    let start = text[..at].rfind(['\r', '\n']).map_or(0, |i| i + 1);
    let end = text[at..].find(['\r', '\n']).map_or(text.len(), |i| at + i);
    start..end
}

fn adjacent(text: &str, line: &Range<usize>, up: bool) -> Option<Range<usize>> {
    if up {
        Some(current(text, line.start.checked_sub(1)?))
    } else if line.end < text.len() {
        let separator = if text[line.end..].starts_with("\r\n") {
            2
        } else {
            1
        };
        Some(current(text, line.end + separator))
    } else {
        None
    }
}

pub(super) fn vertical(text: &str, at: usize, up: bool, column: &mut Option<usize>) -> usize {
    let line = current(text, at);
    let Some(next) = adjacent(text, &line, up) else {
        return if up { 0 } else { text.len() };
    };
    let goal =
        column.get_or_insert_with(|| text[line.start..at.min(line.end)].graphemes(true).count());
    text[next.clone()]
        .grapheme_indices(true)
        .nth(*goal)
        .map_or(next.end, |(offset, _)| next.start + offset)
}

pub(super) fn visible(text: &str, head: usize, first: usize) -> Vec<Range<usize>> {
    let mut rows = Vec::with_capacity(ROWS);
    rows.push(current(text, head));
    while rows.len() < ROWS && rows[0].start > first {
        let Some(line) = adjacent(text, &rows[0], true) else {
            break;
        };
        rows.insert(0, line);
    }
    while rows.len() < ROWS {
        let Some(line) = adjacent(text, rows.last().unwrap(), false) else {
            break;
        };
        rows.push(line);
    }
    // Fill unused rows when moving up from the end or deleting newlines.
    while rows.len() < ROWS {
        let Some(line) = adjacent(text, &rows[0], true) else {
            break;
        };
        rows.insert(0, line);
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserve_windows_line_endings_and_empty_lines() {
        let text = "a\r\n\n雪\rb\n";
        assert_eq!(visible(text, 2, 0), [0..1, 3..3, 4..7, 8..9, 10..10]);
        assert_eq!(visible(text, 10, 10), visible(text, 0, 0));
        assert_eq!(current(text, 2), 0..1);
        assert_eq!(current(text, 3), 3..3);
        assert_eq!(current("", 0), 0..0);
    }

    #[test]
    fn retain_grapheme_column_across_short_lines() {
        let text = "a👩‍🚀b\r\n雪\nme\u{301}ow";
        let start = "a👩‍🚀".len();
        let mut column = None;
        let short = vertical(text, start, false, &mut column);
        assert_eq!(column, Some(2));
        assert!(text[..short].ends_with("雪"));
        let end = vertical(text, short, false, &mut column);
        assert_eq!(&text[end..], "ow");
        assert_eq!(vertical(text, end, true, &mut column), short);
        assert_eq!(vertical(text, short, true, &mut column), start);
    }

    #[test]
    fn keep_the_caret_visible_without_scrolling_on_every_move() {
        let text = "雪\n".repeat(16000);
        let end = text.len();
        let last = visible(&text, end, 0);
        assert_eq!(last.len(), ROWS);
        assert_eq!(last[ROWS - 1], end..end);
        assert_eq!(visible(&text, end - 4, last[0].start), last);
        let top = visible(&text, 4, last[0].start);
        assert_eq!(top[0], 4..7);
        assert_eq!(top[ROWS - 1], 24..27);
    }
}
