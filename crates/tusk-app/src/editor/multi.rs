use std::cell::RefCell;

use gpui::{ClipboardItem, Context, Window};
use tusk_text::{Point as TextPoint, Selection};

use super::Editor;
use crate::actions::*;

fn shift(s: Selection, delta: isize) -> Selection {
    let f = |o: usize| (o as isize + delta).max(0) as usize;
    Selection::new(f(s.anchor), f(s.head))
}

pub fn normalize(primary: Selection, extra: Vec<Selection>) -> Vec<Selection> {
    let mut out: Vec<Selection> = Vec::new();
    let mut all = extra;
    all.sort_by_key(|s| s.start());
    for s in all {
        let overlaps_primary = s.range() == primary.range() || (s.start() < primary.end() && primary.start() < s.end());
        if overlaps_primary {
            continue;
        }
        if let Some(last) = out.last()
            && (last.range() == s.range() || s.start() < last.end())
        {
            continue;
        }
        out.push(s);
    }
    out
}

impl Editor {
    pub(super) fn multi(&mut self, window: &mut Window, cx: &mut Context<Self>, f: impl Fn(&mut Self, &mut Window, &mut Context<Self>)) -> bool {
        if self.extra.is_empty() || self.in_multi {
            return false;
        }
        self.in_multi = true;
        self.completion = None;
        self.buffer.break_undo_group();
        let mut all: Vec<(bool, Selection)> = std::iter::once((true, self.sel)).chain(self.extra.drain(..).map(|s| (false, s))).collect();
        all.sort_by_key(|s| std::cmp::Reverse(s.1.start()));
        let mark = self.buffer.undo_mark();
        let mut done: Vec<(bool, Selection)> = Vec::new();
        for (is_primary, s) in all {
            let len0 = self.buffer.len();
            self.sel = Selection::new(self.buffer.clip(s.anchor), self.buffer.clip(s.head));
            self.goal_x = None;
            f(self, window, cx);
            let delta = self.buffer.len() as isize - len0 as isize;
            if delta != 0 {
                for d in done.iter_mut() {
                    d.1 = shift(d.1, delta);
                }
            }
            done.push((is_primary, self.sel));
        }
        self.completion = None;
        let primary = done.iter().find(|d| d.0).map(|d| d.1).unwrap_or(self.sel);
        if self.buffer.undo_mark() > mark {
            self.buffer.merge_undo_since(mark, primary);
        }
        self.sel = primary;
        self.extra = normalize(primary, done.into_iter().filter(|d| !d.0).map(|d| d.1).collect());
        self.in_multi = false;
        self.autoscroll = true;
        cx.notify();
        true
    }

    pub fn cursor_count(&self) -> usize {
        1 + self.extra.len()
    }

    fn all_selections(&self) -> Vec<Selection> {
        let mut v: Vec<Selection> = std::iter::once(self.sel).chain(self.extra.iter().copied()).collect();
        v.sort_by_key(|s| s.start());
        v
    }

    fn add_selection(&mut self, s: Selection, cx: &mut Context<Self>) {
        let old = self.sel;
        self.extra.push(old);
        self.sel = s;
        self.extra = normalize(self.sel, std::mem::take(&mut self.extra));
        self.autoscroll = true;
        self.cursor_visible = true;
        self.completion = None;
        self.buffer.break_undo_group();
        cx.notify();
    }

    pub(super) fn toggle_caret_at(&mut self, off: usize, cx: &mut Context<Self>) {
        if let Some(i) = self.extra.iter().position(|s| s.is_empty() && s.head == off) {
            self.extra.remove(i);
            cx.notify();
            return;
        }
        if self.sel.is_empty() && self.sel.head == off {
            if let Some(next) = self.extra.pop() {
                self.sel = next;
                cx.notify();
            }
            return;
        }
        self.add_selection(Selection::caret(off), cx);
    }

    pub(super) fn add_caret_vertical(&mut self, up: bool, _: &mut Window, cx: &mut Context<Self>) {
        let sels = self.all_selections();
        let edge = if up { sels.first() } else { sels.last() };
        let Some(edge) = edge.copied() else { return };
        let p = self.buffer.offset_to_point(edge.head);
        let row = if up {
            if p.row == 0 {
                return;
            }
            p.row - 1
        } else {
            if p.row + 1 >= self.buffer.line_count() {
                return;
            }
            p.row + 1
        };
        let col = p.column.min(self.buffer.line_len(row));
        let mut off = self.buffer.point_to_offset(TextPoint::new(row, col));
        off = self.buffer.clip(off);
        self.add_selection(Selection::caret(off), cx);
    }

    fn needle(&mut self, cx: &mut Context<Self>) -> Option<String> {
        if self.sel.is_empty() {
            let r = self.buffer.word_range_at(self.sel.head);
            if r.is_empty() {
                return None;
            }
            self.sel = Selection::new(r.start, r.end);
            self.autoscroll = true;
            cx.notify();
            return None;
        }
        let s = self.buffer.slice(self.sel.range());
        (!s.is_empty()).then_some(s)
    }

    pub(super) fn select_next_occurrence(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        let Some(needle) = self.needle(cx) else { return };
        let text = self.text.clone();
        let taken: Vec<usize> = self.all_selections().iter().map(|s| s.start()).collect();
        let from = self.all_selections().iter().map(|s| s.end()).max().unwrap_or(0);
        let found = text[from.min(text.len())..]
            .match_indices(&needle)
            .map(|(i, _)| from + i)
            .chain(text.match_indices(&needle).map(|(i, _)| i))
            .find(|i| !taken.contains(i));
        match found {
            Some(i) => self.add_selection(Selection::new(i, i + needle.len()), cx),
            None => cx.emit(super::EditorEvent::Status("No more occurrences".into())),
        }
    }

    pub(super) fn unselect_occurrence(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(prev) = self.extra.pop() {
            self.sel = prev;
            self.autoscroll = true;
            cx.notify();
        }
    }

    pub(super) fn select_all_occurrences(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        let needle = match self.needle(cx) {
            Some(n) => n,
            None if !self.sel.is_empty() => self.buffer.slice(self.sel.range()),
            None => return,
        };
        let text = self.text.clone();
        let all: Vec<Selection> = text.match_indices(&needle).map(|(i, _)| Selection::new(i, i + needle.len())).collect();
        if all.is_empty() {
            return;
        }
        let primary = all.iter().copied().find(|s| s.start() <= self.sel.start() && self.sel.start() < s.end().max(s.start() + 1)).unwrap_or(all[0]);
        self.sel = primary;
        self.extra = normalize(primary, all);
        self.buffer.break_undo_group();
        cx.emit(super::EditorEvent::Status(format!("{} carets", self.cursor_count())));
        cx.notify();
    }

    pub(super) fn multi_copy(&mut self, cut: bool, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.extra.is_empty() || self.in_multi {
            return false;
        }
        let parts: Vec<String> = self
            .all_selections()
            .iter()
            .map(|s| if s.is_empty() { self.buffer.line(self.buffer.offset_to_point(s.head).row) } else { self.buffer.slice(s.range()) })
            .collect();
        cx.write_to_clipboard(ClipboardItem::new_string(parts.join("\n")));
        if cut {
            self.multi(window, cx, |e, _, cx| {
                if !e.sel.is_empty() {
                    let r = e.sel.range();
                    e.replace(r, "", tusk_text::EditKind::Other, cx);
                }
            });
        }
        true
    }

    pub(super) fn multi_paste(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.extra.is_empty() || self.in_multi {
            return false;
        }
        let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) else { return true };
        let lines: Vec<String> = text.lines().map(|l| l.to_string()).collect();
        let n = self.cursor_count();
        let queue = RefCell::new(if lines.len() == n { lines } else { vec![text.to_string(); n] });
        self.multi(window, cx, move |e, _, cx| {
            let piece = queue.borrow_mut().pop().unwrap_or_default();
            let r = e.sel.range();
            e.replace(r, &piece, tusk_text::EditKind::Other, cx);
        });
        true
    }

    pub(super) fn act_add_caret_above(&mut self, _: &AddCaretAbove, w: &mut Window, cx: &mut Context<Self>) {
        self.add_caret_vertical(true, w, cx);
    }

    pub(super) fn act_add_caret_below(&mut self, _: &AddCaretBelow, w: &mut Window, cx: &mut Context<Self>) {
        self.add_caret_vertical(false, w, cx);
    }

    pub(super) fn act_select_next(&mut self, _: &SelectNextOccurrence, w: &mut Window, cx: &mut Context<Self>) {
        self.select_next_occurrence(w, cx);
    }

    pub(super) fn act_unselect(&mut self, _: &UnselectOccurrence, w: &mut Window, cx: &mut Context<Self>) {
        self.unselect_occurrence(w, cx);
    }

    pub(super) fn act_select_all_occ(&mut self, _: &SelectAllOccurrences, w: &mut Window, cx: &mut Context<Self>) {
        self.select_all_occurrences(w, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_drops_overlaps() {
        let p = Selection::new(10, 13);
        let v = normalize(p, vec![Selection::new(0, 3), Selection::new(11, 12), Selection::new(0, 3), Selection::new(20, 23)]);
        assert_eq!(v.iter().map(|s| s.range()).collect::<Vec<_>>(), vec![0..3, 20..23]);
    }

    #[test]
    fn shifts_selection() {
        assert_eq!(shift(Selection::new(5, 8), -2).range(), 3..6);
    }
}
