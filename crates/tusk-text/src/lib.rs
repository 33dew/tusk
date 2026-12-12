use std::ops::Range;
use std::time::{Duration, Instant};

use ropey::Rope;
use unicode_segmentation::UnicodeSegmentation;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Point {
    pub row: usize,
    pub column: usize,
}

impl Point {
    pub fn new(row: usize, column: usize) -> Self {
        Self { row, column }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Selection {
    pub anchor: usize,
    pub head: usize,
}

impl Selection {
    pub fn caret(offset: usize) -> Self {
        Self { anchor: offset, head: offset }
    }

    pub fn new(anchor: usize, head: usize) -> Self {
        Self { anchor, head }
    }

    pub fn start(&self) -> usize {
        self.anchor.min(self.head)
    }

    pub fn end(&self) -> usize {
        self.anchor.max(self.head)
    }

    pub fn range(&self) -> Range<usize> {
        self.start()..self.end()
    }

    pub fn is_empty(&self) -> bool {
        self.anchor == self.head
    }

    pub fn reversed(&self) -> bool {
        self.head < self.anchor
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditKind {
    Insert,
    Delete,
    Other,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextEdit {
    pub start_byte: usize,
    pub old_end_byte: usize,
    pub new_end_byte: usize,
    pub start_point: Point,
    pub old_end_point: Point,
    pub new_end_point: Point,
}

#[derive(Clone, Debug)]
struct Change {
    start: usize,
    old: String,
    new: String,
}

#[derive(Clone, Debug)]
struct Transaction {
    id: u64,
    changes: Vec<Change>,
    before: Selection,
    after: Selection,
    kind: EditKind,
    at: Instant,
}

pub struct Buffer {
    rope: Rope,
    undo: Vec<Transaction>,
    redo: Vec<Transaction>,
    next_id: u64,
    saved_id: u64,
    version: u64,
    edits: Vec<TextEdit>,
    line_ending: LineEnding,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineEnding {
    Lf,
    Crlf,
}

impl LineEnding {
    pub fn label(&self) -> &'static str {
        match self {
            LineEnding::Lf => "LF",
            LineEnding::Crlf => "CRLF",
        }
    }
}

const GROUP_WINDOW: Duration = Duration::from_millis(1200);

impl Buffer {
    pub fn new(text: &str) -> Self {
        let line_ending = if text.contains("\r\n") { LineEnding::Crlf } else { LineEnding::Lf };
        let normalized = if line_ending == LineEnding::Crlf { text.replace("\r\n", "\n") } else { text.to_string() };
        Self {
            rope: Rope::from_str(&normalized),
            undo: Vec::new(),
            redo: Vec::new(),
            next_id: 1,
            saved_id: 0,
            version: 0,
            edits: Vec::new(),
            line_ending,
        }
    }

    pub fn line_ending(&self) -> LineEnding {
        self.line_ending
    }

    pub fn text(&self) -> String {
        self.rope.to_string()
    }

    pub fn text_for_save(&self) -> String {
        let text = self.rope.to_string();
        match self.line_ending {
            LineEnding::Lf => text,
            LineEnding::Crlf => text.replace('\n', "\r\n"),
        }
    }

    pub fn rope(&self) -> &Rope {
        &self.rope
    }

    pub fn version(&self) -> u64 {
        self.version
    }

    pub fn len(&self) -> usize {
        self.rope.len_bytes()
    }

    pub fn is_empty(&self) -> bool {
        self.rope.len_bytes() == 0
    }

    pub fn line_count(&self) -> usize {
        self.rope.len_lines()
    }

    pub fn line(&self, row: usize) -> String {
        if row >= self.rope.len_lines() {
            return String::new();
        }
        let mut s = self.rope.line(row).to_string();
        if s.ends_with('\n') {
            s.pop();
        }
        s
    }

    pub fn line_start(&self, row: usize) -> usize {
        let row = row.min(self.rope.len_lines().saturating_sub(1));
        self.rope.line_to_byte(row)
    }

    pub fn line_len(&self, row: usize) -> usize {
        self.line(row).len()
    }

    pub fn line_end(&self, row: usize) -> usize {
        self.line_start(row) + self.line_len(row)
    }

    pub fn offset_to_point(&self, offset: usize) -> Point {
        let offset = self.clip(offset);
        let row = self.rope.byte_to_line(offset);
        let column = offset - self.rope.line_to_byte(row);
        Point { row, column }
    }

    pub fn point_to_offset(&self, point: Point) -> usize {
        if point.row >= self.rope.len_lines() {
            return self.len();
        }
        let start = self.rope.line_to_byte(point.row);
        let line = self.line(point.row);
        start + floor_char_boundary(&line, point.column.min(line.len()))
    }

    pub fn clip(&self, offset: usize) -> usize {
        let offset = offset.min(self.len());
        let mut o = offset;
        while o > 0 && !self.is_char_boundary(o) {
            o -= 1;
        }
        o
    }

    fn is_char_boundary(&self, offset: usize) -> bool {
        if offset == 0 || offset >= self.len() {
            return true;
        }
        let ch = self.rope.byte_to_char(offset);
        self.rope.char_to_byte(ch) == offset
    }

    pub fn slice(&self, range: Range<usize>) -> String {
        let start = self.clip(range.start);
        let end = self.clip(range.end.max(start));
        let cs = self.rope.byte_to_char(start);
        let ce = self.rope.byte_to_char(end);
        self.rope.slice(cs..ce).to_string()
    }

    pub fn char_before(&self, offset: usize) -> Option<char> {
        let offset = self.clip(offset);
        if offset == 0 {
            return None;
        }
        let ci = self.rope.byte_to_char(offset);
        Some(self.rope.char(ci - 1))
    }

    pub fn char_at(&self, offset: usize) -> Option<char> {
        let offset = self.clip(offset);
        if offset >= self.len() {
            return None;
        }
        let ci = self.rope.byte_to_char(offset);
        Some(self.rope.char(ci))
    }

    pub fn prev_boundary(&self, offset: usize) -> usize {
        let p = self.offset_to_point(offset);
        if p.column == 0 {
            return if p.row == 0 { 0 } else { self.line_end(p.row - 1) };
        }
        let line = self.line(p.row);
        let col = line
            .grapheme_indices(true)
            .rev()
            .find_map(|(i, _)| (i < p.column).then_some(i))
            .unwrap_or(0);
        self.line_start(p.row) + col
    }

    pub fn next_boundary(&self, offset: usize) -> usize {
        let p = self.offset_to_point(offset);
        let line = self.line(p.row);
        if p.column >= line.len() {
            return if p.row + 1 >= self.line_count() { self.len() } else { self.line_start(p.row + 1) };
        }
        let col = line
            .grapheme_indices(true)
            .find_map(|(i, _)| (i > p.column).then_some(i))
            .unwrap_or(line.len());
        self.line_start(p.row) + col
    }

    pub fn prev_word_start(&self, offset: usize) -> usize {
        let p = self.offset_to_point(offset);
        if p.column == 0 {
            return self.prev_boundary(offset);
        }
        let line = self.line(p.row);
        let chars: Vec<(usize, char)> = line[..p.column].char_indices().collect();
        let mut i = chars.len();
        while i > 0 && chars[i - 1].1.is_whitespace() {
            i -= 1;
        }
        if i > 0 {
            let class = char_class(chars[i - 1].1);
            while i > 0 && char_class(chars[i - 1].1) == class && !chars[i - 1].1.is_whitespace() {
                i -= 1;
            }
        }
        let col = if i < chars.len() { chars[i].0 } else { p.column };
        self.line_start(p.row) + if i == 0 { 0 } else { col }
    }

    pub fn next_word_end(&self, offset: usize) -> usize {
        let p = self.offset_to_point(offset);
        let line = self.line(p.row);
        if p.column >= line.len() {
            return self.next_boundary(offset);
        }
        let rest: Vec<(usize, char)> = line[p.column..].char_indices().collect();
        let mut i = 0;
        while i < rest.len() && rest[i].1.is_whitespace() {
            i += 1;
        }
        if i < rest.len() {
            let class = char_class(rest[i].1);
            while i < rest.len() && char_class(rest[i].1) == class && !rest[i].1.is_whitespace() {
                i += 1;
            }
        }
        let col = if i < rest.len() { p.column + rest[i].0 } else { line.len() };
        self.line_start(p.row) + col
    }

    pub fn word_range_at(&self, offset: usize) -> Range<usize> {
        let p = self.offset_to_point(offset);
        let line = self.line(p.row);
        let base = self.line_start(p.row);
        let is_word = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
        let mut start = p.column.min(line.len());
        while start > 0 {
            let c = line[..start].chars().next_back().unwrap();
            if !is_word(c) {
                break;
            }
            start -= c.len_utf8();
        }
        let mut end = p.column.min(line.len());
        while end < line.len() {
            let c = line[end..].chars().next().unwrap();
            if !is_word(c) {
                break;
            }
            end += c.len_utf8();
        }
        base + start..base + end
    }

    pub fn edit(&mut self, range: Range<usize>, text: &str, before: Selection, after: Selection, kind: EditKind) {
        self.edit_many(vec![(range, text.to_string())], before, after, kind);
    }

    pub fn edit_many(&mut self, mut changes: Vec<(Range<usize>, String)>, before: Selection, after: Selection, kind: EditKind) {
        changes.sort_by(|a, b| b.0.start.cmp(&a.0.start));
        let mut applied = Vec::new();
        for (range, text) in changes {
            let start = self.clip(range.start);
            let end = self.clip(range.end.max(start));
            let old = self.slice(start..end);
            self.apply(start, end, &text);
            applied.push(Change { start, old, new: text });
        }
        applied.reverse();
        self.redo.clear();
        let now = Instant::now();
        if let Some(last) = self.undo.last_mut() {
            let mergeable = kind != EditKind::Other
                && last.kind == kind
                && last.id != self.saved_id
                && now.duration_since(last.at) < GROUP_WINDOW
                && last.after == before
                && applied.len() == 1
                && last.changes.len() == 1
                && !applied[0].new.contains('\n')
                && contiguous(&last.changes[0], &applied[0]);
            if mergeable {
                let c = applied.remove(0);
                let l = &mut last.changes[0];
                match kind {
                    EditKind::Insert => l.new.push_str(&c.new),
                    EditKind::Delete => {
                        if c.start + c.old.len() == l.start {
                            l.start = c.start;
                            l.old = c.old + &l.old;
                        } else {
                            l.old.push_str(&c.old);
                        }
                    }
                    EditKind::Other => {}
                }
                last.after = after;
                last.at = now;
                return;
            }
        }
        let id = self.next_id;
        self.next_id += 1;
        self.undo.push(Transaction { id, changes: applied, before, after, kind, at: now });
    }

    fn apply(&mut self, start: usize, end: usize, text: &str) {
        let start_point = self.offset_to_point(start);
        let old_end_point = self.offset_to_point(end);
        let cs = self.rope.byte_to_char(start);
        let ce = self.rope.byte_to_char(end);
        self.rope.remove(cs..ce);
        self.rope.insert(cs, text);
        let new_end = start + text.len();
        let new_end_point = self.offset_to_point(new_end);
        self.version += 1;
        self.edits.push(TextEdit {
            start_byte: start,
            old_end_byte: end,
            new_end_byte: new_end,
            start_point,
            old_end_point,
            new_end_point,
        });
    }

    pub fn undo(&mut self) -> Option<Selection> {
        let t = self.undo.pop()?;
        for c in t.changes.iter().rev() {
            self.apply(c.start, c.start + c.new.len(), &c.old);
        }
        let sel = t.before;
        self.redo.push(t);
        Some(sel)
    }

    pub fn redo(&mut self) -> Option<Selection> {
        let t = self.redo.pop()?;
        for c in t.changes.iter() {
            self.apply(c.start, c.start + c.old.len(), &c.new);
        }
        let sel = t.after;
        self.undo.push(t);
        Some(sel)
    }

    pub fn undo_mark(&self) -> usize {
        self.undo.len()
    }

    pub fn merge_undo_since(&mut self, mark: usize, after: Selection) {
        if self.undo.len() <= mark + 1 {
            if let Some(t) = self.undo.get_mut(mark) {
                t.after = after;
                t.kind = EditKind::Other;
            }
            return;
        }
        let rest: Vec<Transaction> = self.undo.drain(mark..).collect();
        let before = rest[0].before;
        let id = rest.last().map(|t| t.id).unwrap_or(0);
        let at = rest.last().map(|t| t.at).unwrap_or_else(Instant::now);
        let changes = rest.into_iter().flat_map(|t| t.changes).collect();
        self.undo.push(Transaction { id, changes, before, after, kind: EditKind::Other, at });
    }

    pub fn break_undo_group(&mut self) {
        if let Some(last) = self.undo.last_mut() {
            last.kind = EditKind::Other;
        }
    }

    pub fn take_edits(&mut self) -> Vec<TextEdit> {
        std::mem::take(&mut self.edits)
    }

    pub fn is_dirty(&self) -> bool {
        self.undo.last().map(|t| t.id).unwrap_or(0) != self.saved_id
    }

    pub fn mark_saved(&mut self) {
        self.saved_id = self.undo.last().map(|t| t.id).unwrap_or(0);
    }

    pub fn replace_all(&mut self, text: &str) {
        let len = self.len();
        let sel = Selection::caret(0);
        self.edit(0..len, text, sel, sel, EditKind::Other);
    }

    pub fn indent_of_line(&self, row: usize) -> String {
        self.line(row).chars().take_while(|c| *c == ' ' || *c == '\t').collect()
    }
}

fn contiguous(prev: &Change, next: &Change) -> bool {
    let prev_end = prev.start + prev.new.len();
    next.start == prev_end || next.start + next.old.len() == prev.start || next.start == prev.start
}

fn char_class(c: char) -> u8 {
    if c.is_alphanumeric() || c == '_' {
        0
    } else if c.is_whitespace() {
        1
    } else {
        2
    }
}

pub fn floor_char_boundary(s: &str, mut i: usize) -> usize {
    if i >= s.len() {
        return s.len();
    }
    while i > 0 && !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merged_undo_reverts_all() {
        let mut b = Buffer::new("a a a");
        let mark = b.undo_mark();
        for off in [4, 2, 0] {
            b.edit(off..off + 1, "bb", Selection::caret(off), Selection::caret(off + 2), EditKind::Other);
        }
        b.merge_undo_since(mark, Selection::caret(2));
        assert_eq!(b.text(), "bb bb bb");
        b.undo();
        assert_eq!(b.text(), "a a a");
        b.redo();
        assert_eq!(b.text(), "bb bb bb");
    }

    #[test]
    fn points_and_offsets() {
        let b = Buffer::new("<?php\necho 'ż';\n");
        assert_eq!(b.line_count(), 3);
        assert_eq!(b.offset_to_point(6), Point::new(1, 0));
        assert_eq!(b.point_to_offset(Point::new(1, 4)), 10);
        assert_eq!(b.line(1), "echo 'ż';");
    }

    #[test]
    fn typing_groups_and_undo() {
        let mut b = Buffer::new("");
        let mut pos = 0;
        for ch in ["a", "b", "c"] {
            b.edit(pos..pos, ch, Selection::caret(pos), Selection::caret(pos + 1), EditKind::Insert);
            pos += 1;
        }
        assert_eq!(b.text(), "abc");
        assert!(b.is_dirty());
        assert_eq!(b.undo(), Some(Selection::caret(0)));
        assert_eq!(b.text(), "");
        assert!(!b.is_dirty());
        b.redo();
        assert_eq!(b.text(), "abc");
    }

    #[test]
    fn backspace_groups() {
        let mut b = Buffer::new("hello");
        b.edit(4..5, "", Selection::caret(5), Selection::caret(4), EditKind::Delete);
        b.edit(3..4, "", Selection::caret(4), Selection::caret(3), EditKind::Delete);
        assert_eq!(b.text(), "hel");
        b.undo();
        assert_eq!(b.text(), "hello");
    }

    #[test]
    fn word_motion() {
        let b = Buffer::new("$order->place($items);");
        assert_eq!(b.next_word_end(0), 1);
        assert_eq!(b.next_word_end(1), 6);
        assert_eq!(b.prev_word_start(13), 8);
        assert_eq!(b.word_range_at(3), 0..6);
    }

    #[test]
    fn crlf_roundtrip() {
        let b = Buffer::new("a\r\nb\r\n");
        assert_eq!(b.text(), "a\nb\n");
        assert_eq!(b.text_for_save(), "a\r\nb\r\n");
    }

    #[test]
    fn edits_reported() {
        let mut b = Buffer::new("ab\ncd");
        b.edit(3..3, "x\n", Selection::caret(3), Selection::caret(5), EditKind::Other);
        let e = b.take_edits();
        assert_eq!(e.len(), 1);
        assert_eq!(e[0].start_point, Point::new(1, 0));
        assert_eq!(e[0].new_end_point, Point::new(2, 0));
    }
}
