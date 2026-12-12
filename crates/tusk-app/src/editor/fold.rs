use gpui::{Context, Window};

use super::Editor;
use crate::actions::*;

#[derive(Clone, Debug, Default)]
pub struct DisplayMap {
    spans: Vec<(usize, usize)>,
}

impl DisplayMap {
    pub fn new(folds: &[(usize, usize)]) -> Self {
        let mut v: Vec<(usize, usize)> = folds.iter().filter(|(s, e)| e > s).map(|(s, e)| (s + 1, *e)).collect();
        v.sort();
        let mut spans: Vec<(usize, usize)> = Vec::new();
        for (a, b) in v {
            match spans.last_mut() {
                Some(last) if a <= last.1 + 1 => last.1 = last.1.max(b),
                _ => spans.push((a, b)),
            }
        }
        Self { spans }
    }

    pub fn hidden(&self, row: usize) -> bool {
        self.spans.iter().any(|(a, b)| row >= *a && row <= *b)
    }

    pub fn to_display(&self, row: usize) -> usize {
        let mut hid = 0;
        for (a, b) in &self.spans {
            if row > *b {
                hid += b - a + 1;
            } else if row >= *a {
                return a - 1 - hid;
            } else {
                break;
            }
        }
        row - hid
    }

    pub fn to_row(&self, d: usize) -> usize {
        let mut row = d;
        for (a, b) in &self.spans {
            if row >= *a {
                row += b - a + 1;
            } else {
                break;
            }
        }
        row
    }

    pub fn total(&self, rows: usize) -> usize {
        rows - self.spans.iter().map(|(a, b)| b - a + 1).sum::<usize>().min(rows)
    }
}

pub fn foldable_ranges(text: &str) -> Vec<(usize, usize)> {
    let b = text.as_bytes();
    let mut out: Vec<(usize, usize)> = Vec::new();
    let mut stack: Vec<(u8, usize)> = Vec::new();
    let mut row = 0usize;
    let mut i = 0usize;
    let mut comment_start: Option<usize> = None;
    while i < b.len() {
        let c = b[i];
        if c == b'\n' {
            row += 1;
            i += 1;
            continue;
        }
        if let Some(start) = comment_start {
            if c == b'*' && b.get(i + 1) == Some(&b'/') {
                if row > start {
                    out.push((start, row));
                }
                comment_start = None;
                i += 2;
            } else {
                i += 1;
            }
            continue;
        }
        match c {
            b'/' if b.get(i + 1) == Some(&b'*') => {
                comment_start = Some(row);
                i += 2;
            }
            b'/' if b.get(i + 1) == Some(&b'/') => {
                while i < b.len() && b[i] != b'\n' {
                    i += 1;
                }
            }
            b'#' if b.get(i + 1) != Some(&b'[') => {
                while i < b.len() && b[i] != b'\n' {
                    i += 1;
                }
            }
            b'\'' | b'"' | b'`' => {
                let q = c;
                i += 1;
                while i < b.len() && b[i] != q {
                    if b[i] == b'\\' {
                        i += 1;
                    } else if b[i] == b'\n' {
                        row += 1;
                    }
                    i += 1;
                }
                i += 1;
            }
            b'{' | b'[' | b'(' => {
                stack.push((c, row));
                i += 1;
            }
            b'}' | b']' | b')' => {
                let open = match c {
                    b'}' => b'{',
                    b']' => b'[',
                    _ => b'(',
                };
                if let Some(pos) = stack.iter().rposition(|(o, _)| *o == open) {
                    let (_, start) = stack[pos];
                    stack.truncate(pos);
                    if row > start {
                        out.push((start, row));
                    }
                }
                i += 1;
            }
            _ => i += 1,
        }
    }
    let lines: Vec<&str> = text.split('\n').collect();
    for r in out.iter_mut() {
        let own = lines.get(r.0).map(|l| l.trim()).unwrap_or("");
        if r.0 > 0 && matches!(own, "{" | "[" | "(") {
            let prev = lines.get(r.0 - 1).map(|l| l.trim()).unwrap_or("");
            if !prev.is_empty() && !prev.ends_with(';') && !prev.ends_with('}') {
                r.0 -= 1;
            }
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0).then(b.1.cmp(&a.1)));
    out.dedup_by_key(|r| r.0);
    out
}

pub fn fold_placeholder(start_line: &str, next_line: &str, end_line: &str) -> String {
    let tail = end_line.trim();
    let open = start_line.trim_end();
    if open.ends_with(['{', '[', '(']) || open.ends_with("/**") || open.ends_with("/*") {
        format!(" ⋯ {tail}")
    } else {
        format!(" {} ⋯ {tail}", next_line.trim())
    }
}

impl Editor {
    pub(crate) fn display_map(&self) -> DisplayMap {
        DisplayMap::new(&self.folds)
    }

    pub(crate) fn foldable_at(&self, row: usize) -> Option<(usize, usize)> {
        self.foldable.iter().copied().find(|(s, _)| *s == row)
    }

    pub(crate) fn is_folded(&self, row: usize) -> bool {
        self.folds.iter().any(|(s, _)| *s == row)
    }

    pub(crate) fn toggle_fold_row(&mut self, row: usize, cx: &mut Context<Self>) {
        if let Some(i) = self.folds.iter().position(|(s, _)| *s == row) {
            self.folds.remove(i);
        } else if let Some(r) = self.foldable_at(row) {
            self.folds.push(r);
            self.move_out_of_folds();
        }
        cx.notify();
    }

    fn move_out_of_folds(&mut self) {
        let dm = self.display_map();
        let p = self.buffer.offset_to_point(self.sel.head);
        if dm.hidden(p.row) {
            let start = dm.to_row(dm.to_display(p.row));
            let off = self.buffer.line_end(start);
            self.sel = tusk_text::Selection::caret(off);
        }
    }

    pub(crate) fn unfold_row(&mut self, row: usize) -> bool {
        let before = self.folds.len();
        self.folds.retain(|(s, e)| !(row > *s && row <= *e));
        before != self.folds.len()
    }

    pub(super) fn adjust_folds(&mut self, edits: &[(usize, usize, usize)]) {
        if self.folds.is_empty() {
            return;
        }
        for (r0, old_end, new_end) in edits {
            let delta = *new_end as isize - *old_end as isize;
            self.folds.retain_mut(|(s, e)| {
                if *e < *r0 {
                    return true;
                }
                if *s > *old_end {
                    *s = (*s as isize + delta) as usize;
                    *e = (*e as isize + delta) as usize;
                    return true;
                }
                *r0 == *s && *old_end == *s && delta == 0
            });
        }
        let foldable = self.foldable.clone();
        self.folds.retain_mut(|(s, e)| match foldable.iter().find(|(fs, _)| fs == s) {
            Some((_, fe)) => {
                *e = *fe;
                true
            }
            None => false,
        });
    }

    fn caret_fold_target(&self) -> Option<(usize, usize)> {
        let row = self.buffer.offset_to_point(self.sel.head).row;
        if let Some(f) = self.folds.iter().copied().find(|(s, _)| *s == row) {
            return Some(f);
        }
        self.foldable.iter().copied().filter(|(s, e)| *s <= row && row <= *e).max_by_key(|(s, _)| *s)
    }

    pub(super) fn act_fold(&mut self, _: &Fold, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(r) = self.caret_fold_target()
            && !self.is_folded(r.0)
        {
            self.folds.push(r);
            self.move_out_of_folds();
            self.autoscroll = true;
            cx.notify();
        }
    }

    pub(super) fn act_unfold(&mut self, _: &Unfold, _: &mut Window, cx: &mut Context<Self>) {
        let row = self.buffer.offset_to_point(self.sel.head).row;
        let before = self.folds.len();
        self.folds.retain(|(s, e)| !(*s <= row && row <= *e));
        if before != self.folds.len() {
            cx.notify();
        }
    }

    pub(super) fn act_fold_all(&mut self, _: &FoldAll, _: &mut Window, cx: &mut Context<Self>) {
        let mut out: Vec<(usize, usize)> = Vec::new();
        let text = self.text.clone();
        for (s, e) in self.foldable.iter().copied() {
            if out.iter().any(|(os, oe)| s > *os && e <= *oe) {
                continue;
            }
            let line = text.lines().nth(s).unwrap_or("");
            let t = line.trim_start();
            let depth = line.len() - t.len();
            let is_member = depth > 0 && (t.contains("function ") || t.starts_with("/**") || t.starts_with("/*"));
            if is_member {
                out.push((s, e));
            }
        }
        self.folds = out;
        self.move_out_of_folds();
        self.autoscroll = true;
        cx.notify();
    }

    pub(super) fn act_unfold_all(&mut self, _: &UnfoldAll, _: &mut Window, cx: &mut Context<Self>) {
        self.folds.clear();
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_mapping() {
        let dm = DisplayMap::new(&[(2, 5), (8, 9)]);
        assert_eq!(dm.to_display(2), 2);
        assert_eq!(dm.to_display(4), 2);
        assert_eq!(dm.to_display(6), 3);
        assert_eq!(dm.to_display(8), 5);
        assert_eq!(dm.to_display(10), 6);
        assert_eq!(dm.to_row(3), 6);
        assert_eq!(dm.to_row(6), 10);
        assert_eq!(dm.total(12), 8);
        assert!(dm.hidden(3) && !dm.hidden(2) && !dm.hidden(6));
    }

    #[test]
    fn nested_folds_merge() {
        let dm = DisplayMap::new(&[(1, 10), (3, 5)]);
        assert_eq!(dm.to_display(11), 2);
        assert_eq!(dm.total(12), 3);
    }

    #[test]
    fn finds_braces_ignoring_strings() {
        let src = "<?php\nclass A\n{\n    public function f()\n    {\n        $s = '{';\n        return [\n            1,\n        ];\n    }\n}\n/**\n * doc\n */\n";
        let f = foldable_ranges(src);
        assert!(f.contains(&(1, 10)));
        assert!(f.contains(&(3, 9)));
        assert!(f.contains(&(6, 8)));
        assert!(f.contains(&(11, 13)));
    }
}
