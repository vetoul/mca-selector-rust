//! A field stores its selection in UTF-8 bytes. Native text services use
//! UTF-16 units, while a single keyboard step follows a Unicode grapheme.
use std::{collections::VecDeque, ops::Range};
use unicode_segmentation::UnicodeSegmentation;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) struct Caret {
    pub anchor: usize,
    pub head: usize,
}

impl Caret {
    pub fn select(range: Range<usize>) -> Self {
        Self {
            anchor: range.start,
            head: range.end,
        }
    }
    pub fn range(self) -> Range<usize> {
        self.head.min(self.anchor)..self.head.max(self.anchor)
    }
    pub fn go(&mut self, index: usize, extend: bool) {
        if !extend {
            self.anchor = index;
        }
        self.head = index;
    }
    pub fn move_by(&mut self, text: &str, left: bool, word: bool, extend: bool) {
        let selection = self.range();
        let to = if !extend && !selection.is_empty() {
            if left { selection.start } else { selection.end }
        } else {
            neighbor(text, self.head, left, word)
        };
        self.go(to, extend);
    }
}

fn neighbor(text: &str, pos: usize, left: bool, word: bool) -> usize {
    match (left, word) {
        (true, true) => text[..pos]
            .unicode_word_indices()
            .next_back()
            .map_or(0, |(i, _)| i),
        (false, true) => text[pos..]
            .unicode_word_indices()
            .find(|(i, _)| *i > 0)
            .map_or(text.len(), |(i, _)| pos + i),
        (true, false) => text[..pos]
            .grapheme_indices(true)
            .next_back()
            .map_or(0, |(i, _)| i),
        (false, false) => pos + text[pos..].graphemes(true).next().map_or(0, str::len),
    }
}

pub(super) fn word_at(text: &str, pos: usize) -> Range<usize> {
    text.split_word_bound_indices()
        .find(|(i, token)| i + token.len() > pos)
        .map_or(pos..pos, |(i, token)| i..i + token.len())
}

fn byte_offset(text: &str, units: usize) -> usize {
    let mut current = 0;
    for (index, ch) in text.char_indices() {
        current += ch.len_utf16();
        if current > units {
            return index;
        }
    }
    text.len()
}

pub(super) fn bytes(text: &str, units: Range<usize>) -> Range<usize> {
    let start = byte_offset(text, units.start);
    start..byte_offset(text, units.end).max(start)
}

pub(super) fn utf16(text: &str, range: Range<usize>) -> Range<usize> {
    let start = text[..range.start].encode_utf16().count();
    start..start + text[range].encode_utf16().count()
}

struct Snapshot {
    value: String,
    caret: Caret,
}

#[derive(Default)]
struct History {
    entries: VecDeque<Snapshot>,
    bytes: usize,
}

impl History {
    fn push(&mut self, value: String, caret: Caret) {
        self.bytes += value.len();
        self.entries.push_back(Snapshot { value, caret });
        // Limit a long pasted script independently from ordinary short inputs.
        while self.entries.len() > 64 || self.bytes > 1024 * 1024 {
            let Some(item) = self.entries.pop_front() else {
                break;
            };
            self.bytes -= item.value.len();
        }
    }
    fn pop(&mut self) -> Option<Snapshot> {
        let step = self.entries.pop_back()?;
        self.bytes -= step.value.len();
        Some(step)
    }
}

#[derive(Default)]
pub(super) struct Buffer {
    pub caret: Caret,
    pub marked: Option<Range<usize>>,
    undo: History,
    redo: History,
}

impl Buffer {
    pub fn selected(text: &str) -> Self {
        Self {
            caret: Caret::select(0..text.len()),
            ..Self::default()
        }
    }
    pub fn history(&mut self, value: &mut String, forward: bool) {
        let (from, to) = if forward {
            (&mut self.redo, &mut self.undo)
        } else {
            (&mut self.undo, &mut self.redo)
        };
        if let Some(step) = from.pop() {
            to.push(std::mem::replace(value, step.value), self.caret);
            self.caret = step.caret;
            self.marked = None;
        }
    }
    pub fn delete(&mut self, value: &mut String, left: bool, word: bool) {
        let mut range = self.caret.range();
        if range.is_empty() {
            let other = neighbor(value, self.caret.head, left, word);
            range = range.start.min(other)..range.end.max(other);
        }
        self.replace(value, range, "", false);
    }
    fn replace(&mut self, value: &mut String, range: Range<usize>, text: &str, compose: bool) {
        // Consecutive pre-edits and the final IME commit undo as a single edit.
        if value[range.clone()] != *text {
            if self.marked.is_none() {
                self.undo.push(value.clone(), self.caret);
                self.redo = History::default();
            }
            value.replace_range(range.clone(), text);
        }
        let end = range.start + text.len();
        self.marked = (compose && !text.is_empty()).then_some(range.start..end);
        self.caret.go(end, false);
    }
    pub fn insert(
        &mut self,
        value: &mut String,
        range: Option<Range<usize>>,
        input: &str,
        multiline: bool,
        compose: bool,
        selection: Option<Range<usize>>,
    ) -> Result<(), usize> {
        let target = range
            .map(|r| bytes(value, r))
            .or_else(|| self.marked.clone())
            .unwrap_or_else(|| self.caret.range());
        let limit = if multiline { 65544 } else { 4096 };
        let kept = value[..target.start].chars().count() + value[target.end..].chars().count();
        let mut fragment = String::new();
        for (i, c) in input
            .chars()
            .filter(|c| !c.is_control() || (multiline && matches!(c, '\r' | '\n' | '\t')))
            .enumerate()
        {
            if kept + i >= limit {
                return Err(limit);
            }
            fragment.push(c);
        }
        if fragment.is_empty() && !input.is_empty() {
            return Ok(());
        }
        let start = target.start;
        self.replace(value, target, &fragment, compose);
        if compose && let Some(units) = selection {
            let local = bytes(&fragment, units);
            self.caret = Caret::select(start + local.start..start + local.end);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{Buffer, Caret, bytes, utf16, word_at};

    #[test]
    fn every_boundary_round_trips_to_windows_units() {
        let text = "木🌊e\u{301}abc𐀀";
        for (start, _) in text.char_indices() {
            for end in start..=text.len() {
                if text.is_char_boundary(end) {
                    let range = start..end;
                    assert_eq!(bytes(text, utf16(text, range.clone())), range);
                }
            }
        }
        assert_eq!(&text[bytes(text, 1..3)], "🌊");
        assert_eq!(&text[bytes(text, 2..3)], "🌊");
        assert_eq!(bytes(text, 80..99), text.len()..text.len());
    }

    #[test]
    fn shift_selection_handles_combining_marks_and_emoji() {
        let mut value = "a👨‍👦e\u{301}".to_string();
        let mut buffer = Buffer::default();
        buffer.caret.go(value.len(), false);
        buffer.caret.move_by(&value, true, false, true);
        assert_eq!(&value[buffer.caret.range()], "e\u{301}");
        buffer.caret.move_by(&value, true, false, true);
        assert_eq!(&value[buffer.caret.range()], "👨‍👦e\u{301}");
        buffer.caret.move_by(&value, false, false, false);
        assert_eq!(buffer.caret.range(), value.len()..value.len());
        buffer.delete(&mut value, true, false);
        assert_eq!(value, "a👨‍👦");
        buffer.delete(&mut value, true, false);
        assert_eq!(value, "a");
        buffer.history(&mut value, false);
        assert_eq!(value, "a👨‍👦");
    }

    #[test]
    fn word_navigation_and_reversed_selection() {
        let value = "DataVersion >= 3465";
        let mut caret = Caret::default();
        caret.move_by(value, false, true, false);
        assert_eq!(&value[caret.head..], "3465");
        caret.move_by(value, true, true, true);
        assert_eq!(caret.head, 0);
        assert_eq!(&value[caret.range()], "DataVersion >= ");
        assert_eq!(&value[word_at(value, 2)], "DataVersion");
        assert_eq!(&value[word_at(value, value.len() - 1)], "3465");
        assert!(word_at("", 0).is_empty());
    }

    #[test]
    fn replace_one_operand_then_undo_and_branch() {
        let mut query = "InhabitedTime < 1200".to_owned();
        let mut editing = Buffer::selected(&query);
        editing.caret = Caret::select(query.len() - 4..query.len());
        editing
            .insert(&mut query, None, "6000", true, false, None)
            .unwrap();
        assert_eq!(query, "InhabitedTime < 6000");
        editing.history(&mut query, false);
        assert_eq!(&query[editing.caret.range()], "1200");
        editing.history(&mut query, true);
        assert_eq!(query, "InhabitedTime < 6000");
        editing.history(&mut query, false);
        editing
            .insert(&mut query, None, "500", true, false, None)
            .unwrap();
        editing.history(&mut query, true);
        assert_eq!(query, "InhabitedTime < 500");
    }

    #[test]
    fn composition_updates_replace_only_the_mark_and_undo_once() {
        let mut text = "🌊old!".to_owned();
        let mut buf = Buffer::default();
        buf.insert(&mut text, Some(2..5), "n", false, true, Some(1..1))
            .unwrap();
        assert_eq!(text, "🌊n!");
        buf.insert(&mut text, None, "にほ", false, true, Some(1..2))
            .unwrap();
        assert_eq!(text, "🌊にほ!");
        assert_eq!(&text[buf.caret.range()], "ほ");
        assert_eq!(utf16(&text, buf.marked.clone().unwrap()), 2..4);
        buf.insert(&mut text, None, "日本", false, false, None)
            .unwrap();
        assert_eq!(text, "🌊日本!");
        assert!(buf.marked.is_none());
        buf.history(&mut text, false);
        assert_eq!(text, "🌊old!");
        buf.history(&mut text, true);
        assert_eq!(text, "🌊日本!");
    }

    #[test]
    fn oversized_paste_is_atomic_and_multiline_text_is_preserved() {
        let mut text = "abc".to_string();
        let mut buf = Buffer::selected(&text);
        assert_eq!(
            buf.insert(&mut text, None, &"界".repeat(4097), false, false, None),
            Err(4096)
        );
        assert_eq!(text, "abc");
        assert_eq!(buf.caret.range(), 0..3);
        assert!(buf.undo.entries.is_empty());
        let script = "a\nb\tc\r\n";
        buf.insert(&mut text, None, script, true, false, None)
            .unwrap();
        assert_eq!(text, script);
        buf.insert(&mut text, None, "x\ty\nz", false, false, None)
            .unwrap();
        assert_eq!(text, format!("{script}xyz"));
    }

    #[test]
    fn editing_history_is_bounded_by_bytes_and_count() {
        let mut buf = Buffer::default();
        let mut text = "界".repeat(65500);
        for _ in 0..20 {
            buf.delete(&mut text, false, false);
        }
        assert!(buf.undo.bytes <= 1024 * 1024);
        assert!(buf.undo.entries.len() < 10);
        let mut small = "q".repeat(128);
        let mut tiny = Buffer::default();
        for _ in 0..100 {
            tiny.delete(&mut small, false, false);
        }
        assert_eq!(tiny.undo.entries.len(), 64);
    }
}
