//! A field stores its selection in UTF-8 bytes. Native text services use
//! UTF-16 units, while a single keyboard step follows a Unicode grapheme.
use std::{collections::VecDeque, ops::Range};
use unicode_segmentation::UnicodeSegmentation;

pub(super) const LINE_LIMIT: usize = 4096;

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

// Restore only the text displaced by this change. A typed character
// needs an empty replacement and its byte range in the new value.
struct Edit {
    range: Range<usize>,
    restore: Box<str>,
    caret: Caret,
}

impl Edit {
    fn inverse(value: &str, range: Range<usize>, inserted: usize, caret: Caret) -> Self {
        Self {
            range: range.start..range.start + inserted,
            restore: value[range].into(),
            caret,
        }
    }

    fn compose(&mut self, value: &str, range: &Range<usize>, inserted: usize) {
        // A native pre-edit can move or grow beyond the previous mark.
        // Only the text outside the old range still comes from the original.
        let start = self.range.start.min(range.start);
        let end = self.range.end.max(range.end);
        if start < self.range.start || end > self.range.end {
            let prefix = &value[start..self.range.start];
            let suffix = &value[self.range.end..end];
            self.restore = [prefix, &self.restore, suffix].concat().into_boxed_str();
        }
        self.range = start..end - range.len() + inserted;
    }
}

#[derive(Default)]
struct History {
    entries: VecDeque<Edit>,
    bytes: usize,
}

impl History {
    fn push(&mut self, edit: Edit) {
        self.bytes += edit.restore.len();
        self.entries.push_back(edit);
        // Limit a long pasted script independently from ordinary short inputs.
        while self.entries.len() > 64 || self.bytes > 1024 * 1024 {
            let Some(item) = self.entries.pop_front() else {
                break;
            };
            self.bytes -= item.restore.len();
        }
    }
    fn pop(&mut self) -> Option<Edit> {
        let step = self.entries.pop_back()?;
        self.bytes -= step.restore.len();
        Some(step)
    }
}

#[derive(Default)]
pub(super) struct Buffer {
    pub caret: Caret,
    pub marked: Option<Range<usize>>,
    composing: Option<Edit>,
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
    pub fn unmark(&mut self) {
        self.marked = None;
        if let Some(edit) = self.composing.take() {
            self.undo.push(edit);
        }
    }

    pub fn history(&mut self, value: &mut String, forward: bool) {
        self.unmark();
        let (from, to) = if forward {
            (&mut self.redo, &mut self.undo)
        } else {
            (&mut self.undo, &mut self.redo)
        };
        if let Some(step) = from.pop() {
            to.push(Edit::inverse(
                value,
                step.range.clone(),
                step.restore.len(),
                self.caret,
            ));
            value.replace_range(step.range, &step.restore);
            self.caret = step.caret;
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
            if let Some(edit) = &mut self.composing {
                edit.compose(value, &range, text.len());
            } else {
                self.composing = Some(Edit::inverse(value, range.clone(), text.len(), self.caret));
                self.redo = History::default();
            }
            value.replace_range(range.clone(), text);
        }
        let end = range.start + text.len();
        if compose && !text.is_empty() {
            self.marked = Some(range.start..end);
        } else {
            self.unmark();
        }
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
        let limit = if multiline { 65544 } else { LINE_LIMIT };
        let allowed = |c: char| !c.is_control() || (multiline && matches!(c, '\r' | '\n' | '\t'));
        // The byte count bounds the number of characters. For normal typing
        // we can borrow the input without walking the rest of the document.
        let mut filtered = String::new();
        let fragment = if value.len() - target.len() + input.len() <= limit
            && input.chars().all(allowed)
        {
            input
        } else {
            let kept = value[..target.start].chars().count() + value[target.end..].chars().count();
            for (i, c) in input.chars().filter(|&c| allowed(c)).enumerate() {
                if kept + i >= limit {
                    return Err(limit);
                }
                filtered.push(c);
            }
            filtered.as_str()
        };
        if fragment.is_empty() && !input.is_empty() {
            return Ok(());
        }
        let start = target.start;
        self.replace(value, target, fragment, compose);
        if compose && let Some(units) = selection {
            let local = bytes(fragment, units);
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
    fn character_limits_allow_utf8_and_reject_the_entire_overflowing_edit() {
        for (multiline, limit) in [(false, 4096), (true, 65544)] {
            let mut text = "a".repeat(limit - 1);
            let mut buffer = Buffer::default();
            buffer.caret.go(text.len(), false);
            buffer
                .insert(&mut text, None, "🌊", multiline, false, None)
                .unwrap();
            assert!(text.ends_with('🌊'));
            assert_eq!(
                buffer.insert(&mut text, None, "x", multiline, false, None),
                Err(limit)
            );
            assert_eq!(buffer.undo.entries.len(), 1);
            assert_eq!(buffer.undo.bytes, 0);
            buffer.caret = Caret::select(limit - 1..text.len());
            buffer
                .insert(&mut text, None, "\0界", multiline, false, None)
                .unwrap();
            assert!(text.ends_with('界'));
            buffer.history(&mut text, false);
            assert!(text.ends_with('🌊'));
            assert_eq!(&text[buffer.caret.range()], "🌊");
        }
    }

    #[test]
    fn retargeted_composition_undo_and_redo_cover_all_relative_ranges() {
        let original = "a界🌊c";
        for left in 0..=4 {
            for right in left..=4 {
                let mut start = original.to_owned();
                let at = |s: &str, n| s.char_indices().nth(n).map_or(s.len(), |(i, _)| i);
                let range = at(original, left)..at(original, right);
                let units = utf16(original, range.clone());
                start.replace_range(range, "星x");
                for a in 0..=start.chars().count() {
                    for b in a..=start.chars().count() {
                        let range = at(&start, a)..at(&start, b);
                        let next = utf16(&start, range.clone());
                        let mut expected = start.clone();
                        expected.replace_range(range, "🐝");
                        let mut text = original.to_owned();
                        let mut buf = Buffer::default();
                        buf.insert(&mut text, Some(units.clone()), "星x", true, true, None)
                            .unwrap();
                        buf.insert(&mut text, Some(next), "🐝", true, false, None)
                            .unwrap();
                        assert_eq!(text, expected);
                        buf.history(&mut text, false);
                        assert_eq!(text, original);
                        buf.history(&mut text, true);
                        assert_eq!(text, expected);
                    }
                }
            }
        }
    }

    #[test]
    fn editing_history_is_bounded_by_bytes_and_count() {
        let mut buf = Buffer::default();
        let mut text = "界".repeat(65500);
        for _ in 0..100 {
            buf.delete(&mut text, false, false);
        }
        assert_eq!(buf.undo.entries.len(), 64);
        assert_eq!(buf.undo.bytes, 64 * "界".len());
        for _ in 0..64 {
            buf.history(&mut text, false);
        }
        assert_eq!(text, "界".repeat(65500 - 36));
        assert_eq!(buf.redo.bytes, 0);
        for _ in 0..64 {
            buf.history(&mut text, true);
        }
        assert_eq!(text, "界".repeat(65500 - 100));

        // Whole-field pastes still obey the independent byte limit.
        for ch in 'a'..='z' {
            buf.caret = Caret::select(0..text.len());
            let input = format!("{ch}{}", "界".repeat(65500));
            buf.insert(&mut text, None, &input, true, false, None)
                .unwrap();
        }
        assert_eq!(buf.undo.entries.len(), 5);
        assert!(buf.undo.bytes <= 1024 * 1024);
        for _ in 0..6 {
            buf.history(&mut text, false);
        }
        assert!(text.starts_with('u'));
        assert!(buf.undo.entries.is_empty());
    }

    #[test]
    fn composition_can_move_and_begin_with_an_unchanged_preedit() {
        let mut buf = Buffer::default();
        let mut text = "🌊abc".to_string();
        buf.insert(&mut text, Some(2..3), "a", true, true, Some(0..1))
            .unwrap();
        buf.insert(&mut text, None, "雪", true, true, None).unwrap();
        buf.insert(&mut text, Some(4..5), "星", true, false, None)
            .unwrap();
        assert_eq!(text, "🌊雪b星");
        let end = buf.caret;
        buf.history(&mut text, false);
        assert_eq!(text, "🌊abc");
        assert_eq!(buf.caret.range(), 4..5);
        assert!(buf.undo.entries.is_empty());
        buf.history(&mut text, true);
        assert_eq!((text.as_str(), buf.caret), ("🌊雪b星", end));
        let original = Caret {
            anchor: text.len(),
            head: 4,
        };
        buf.caret = original;
        buf.insert(&mut text, Some(0..2), "月", true, true, None)
            .unwrap();
        buf.unmark();
        buf.insert(&mut text, None, "!", true, false, None).unwrap();
        buf.history(&mut text, false);
        assert_eq!(text, "月雪b星");
        buf.history(&mut text, false);
        assert_eq!((text.as_str(), buf.caret), ("🌊雪b星", original));
    }
}
