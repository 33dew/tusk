use std::ops::Range;

use gpui::{
    App, Bounds, ContentMask, Element, ElementId, ElementInputHandler, Entity, GlobalElementId, Hsla, InspectorElementId,
    LayoutId, PaintQuad, Pixels, Point, ShapedLine, SharedString, Style, TextAlign, TextRun, UnderlineStyle, Window, fill, font, point, px,
    relative, size,
};
use tusk_git::GutterMark;
use tusk_php::Severity;

use super::{Editor, EditorMode, Layout, map_col};
use crate::theme::{ActiveTheme, UI_FONT};

const MAX_LINE: usize = 4000;

pub struct EditorElement {
    editor: Entity<Editor>,
}

impl EditorElement {
    pub fn new(editor: Entity<Editor>) -> Self {
        Self { editor }
    }
}

pub struct Prepaint {
    gutter: Vec<(Point<Pixels>, ShapedLine)>,
    marks: Vec<PaintQuad>,
    backgrounds: Vec<PaintQuad>,
    lines: Vec<(Point<Pixels>, ShapedLine)>,
    cursor: Option<PaintQuad>,
    carets: Vec<PaintQuad>,
    scrollbar: Vec<PaintQuad>,
    text_bounds: Bounds<Pixels>,
    layout: Option<Layout>,
}

#[derive(Clone, Copy, PartialEq)]
struct Look {
    color: Hsla,
    underline: Option<(Hsla, bool)>,
}

fn expand(line: &str, tab: usize) -> (String, Option<Vec<usize>>) {
    let tab = tab.max(1);
    if !line.contains('\t') {
        return (line.to_string(), None);
    }
    let mut out = String::with_capacity(line.len() + 8);
    let mut map = Vec::with_capacity(line.len() + 1);
    let mut col = 0usize;
    for (i, ch) in line.char_indices() {
        for _ in 0..ch.len_utf8() {
            map.push(out.len());
        }
        let _ = i;
        if ch == '\t' {
            let n = tab - col % tab;
            out.extend(std::iter::repeat_n(' ', n));
            col += n;
        } else {
            out.push(ch);
            col += 1;
        }
    }
    map.push(out.len());
    (out, Some(map))
}

fn clip_line(s: &str) -> &str {
    if s.len() <= MAX_LINE {
        s
    } else {
        &s[..tusk_text::floor_char_boundary(s, MAX_LINE)]
    }
}

impl Element for EditorElement {
    type RequestLayoutState = ();
    type PrepaintState = Prepaint;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, window: &mut Window, cx: &mut App) -> (LayoutId, ()) {
        let e = self.editor.read(cx);
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = match e.mode {
            EditorMode::Full => relative(1.).into(),
            _ => e.content_height().into(),
        };
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Prepaint {
        let t = cx.theme().clone();
        let focused = self.editor.read(cx).focus.is_focused(window);
        let editor = self.editor.clone();
        editor.update(cx, |e, _| {
            let full = e.mode == EditorMode::Full;
            let family: SharedString = if e.mono { e.font_family.clone() } else { UI_FONT.into() };
            let fnt = font(family);
            let fs = e.font_size;
            let lh = e.line_height;
            let ts = window.text_system().clone();
            let char_width = ts.shape_line("m".into(), fs, &[run(1, &fnt, t.tx, None)], None).width;
            let rows = e.buffer.line_count();
            let digits = rows.max(1).to_string().len().max(3);
            let gutter_w = if full { char_width * digits as f32 + px(40.) } else { px(0.) };
            let scrollbar_w = if full { px(12.) } else { px(0.) };
            let top_pad = e.top_pad();
            let view_h = bounds.size.height;
            let text_w = bounds.size.width - gutter_w - scrollbar_w;
            let cursor_pt = e.buffer.offset_to_point(e.sel.head);
            if full && !e.folds.is_empty() && e.display_map().hidden(cursor_pt.row) {
                e.unfold_row(cursor_pt.row);
            }
            let dm = e.display_map();
            let drows = dm.total(rows);
            let total = lh * drows as f32;
            if e.autoscroll && full {
                let cy = lh * dm.to_display(cursor_pt.row) as f32;
                let margin = lh * 2.;
                if cy < e.scroll.y + margin {
                    e.scroll.y = (cy - margin).max(px(0.));
                } else if cy + lh + top_pad > e.scroll.y + view_h - margin {
                    e.scroll.y = cy + lh + top_pad - view_h + margin;
                }
            }
            if full {
                let max_y = (total - lh).max(px(0.));
                e.scroll.y = e.scroll.y.clamp(px(0.), max_y);
            } else {
                e.scroll.y = px(0.);
                if let EditorMode::MultiLine { .. } = e.mode {
                    if e.autoscroll {
                        let cy = lh * cursor_pt.row as f32;
                        if cy < e.scroll.y {
                            e.scroll.y = cy;
                        } else if cy + lh > e.scroll.y + view_h {
                            e.scroll.y = cy + lh - view_h;
                        }
                    }
                }
            }

            let first_d = ((e.scroll.y - top_pad).max(px(0.)) / lh) as usize;
            let visible = (view_h / lh).ceil() as usize + 2;
            let last_d = (first_d + visible).min(drows);
            let first_d = first_d.min(last_d);
            let row_list: Vec<usize> = (first_d..last_d).map(|d| dm.to_row(d)).filter(|r| *r < rows).collect();
            let first_row = row_list.first().copied().unwrap_or(0);
            let last_row = row_list.last().map(|r| r + 1).unwrap_or(first_row);
            let idx_of = |row: usize| row_list.binary_search(&row).ok();

            let range_start = e.buffer.line_start(first_row);
            let range_end = if last_row < rows { e.buffer.line_start(last_row) } else { e.buffer.len() };
            let hl = e.highlights(range_start..range_end);
            let diags: Vec<(Range<usize>, Hsla)> = e
                .diagnostics
                .iter()
                .filter(|d| d.range.end >= range_start && d.range.start <= range_end)
                .map(|d| {
                    let c = match d.severity {
                        Severity::Error => t.err,
                        Severity::Warning => t.warn,
                        Severity::Info => t.info,
                    };
                    (d.range.clone(), c)
                })
                .collect();

            let empty = e.buffer.is_empty();
            let mut shaped = Vec::with_capacity(row_list.len());
            let mut maps = Vec::with_capacity(row_list.len());
            let mut hi = 0usize;
            for &row in &row_list {
                let raw = e.buffer.line(row);
                let line = clip_line(raw.trim_end_matches(['\n', '\r']));
                let ls = e.buffer.line_start(row);
                let le = ls + line.len();
                let mut looks = vec![Look { color: t.tx, underline: None }; line.len()];
                while hi < hl.len() && hl[hi].0.end <= ls {
                    hi += 1;
                }
                let mut j = hi;
                while j < hl.len() && hl[j].0.start < le {
                    let (r, k) = &hl[j];
                    let c = t.syntax(*k);
                    for b in r.start.max(ls)..r.end.min(le) {
                        looks[b - ls].color = c;
                    }
                    j += 1;
                }
                for (r, c) in &diags {
                    if r.end < ls || r.start > le || line.is_empty() {
                        continue;
                    }
                    let mut s = r.start.max(ls);
                    let mut en = r.end.min(le);
                    if en <= s {
                        if s >= le {
                            s = le - line[..line.len()].chars().last().map(|c| c.len_utf8()).unwrap_or(1);
                        }
                        en = (s + line[s - ls..].chars().next().map(|c| c.len_utf8()).unwrap_or(1)).min(le);
                    }
                    for b in s..en {
                        looks[b - ls].underline = Some((*c, true));
                    }
                }
                if let Some(link) = &e.link {
                    for b in link.start.max(ls)..link.end.min(le) {
                        looks[b - ls] = Look { color: t.fn_, underline: Some((t.fn_, false)) };
                    }
                }
                if let Some(m) = &e.marked {
                    for b in m.start.max(ls)..m.end.min(le) {
                        looks[b - ls].underline = Some((looks[b - ls].color, false));
                    }
                }
                let (display, map) = expand(line, e.tab_size);
                let mut runs: Vec<TextRun> = Vec::new();
                let push = |len: usize, look: Look, runs: &mut Vec<TextRun>| {
                    if len == 0 {
                        return;
                    }
                    if let Some(last) = runs.last_mut() {
                        if last.color == look.color && last.underline.map(|u| (u.color.unwrap_or(look.color), u.wavy)) == look.underline {
                            last.len += len;
                            return;
                        }
                    }
                    runs.push(run(len, &fnt, look.color, look.underline));
                };
                let mut b = 0;
                while b < line.len() {
                    let ch_len = line[b..].chars().next().map(|c| c.len_utf8()).unwrap_or(1);
                    let dlen = match &map {
                        Some(m) => m[b + ch_len] - m[b],
                        None => ch_len,
                    };
                    push(dlen, looks[b], &mut runs);
                    b += ch_len;
                }
                let (text, runs) = if empty && !full && row == 0 && !e.placeholder.is_empty() {
                    let p = e.placeholder.clone();
                    let r = vec![run(p.len(), &fnt, t.tx3, None)];
                    (p, r)
                } else if let Some((_, end)) = e.folds.iter().find(|(s, _)| *s == row).filter(|_| full) {
                    let extra = super::fold::fold_placeholder(&e.buffer.line(row), &e.buffer.line(row + 1), &e.buffer.line(*end));
                    let mut runs = runs;
                    runs.push(run(extra.len(), &fnt, t.tx3, None));
                    (SharedString::from(format!("{display}{extra}")), runs)
                } else {
                    (SharedString::from(display), runs)
                };
                shaped.push(ts.shape_line(text, fs, &runs, None));
                maps.push(map);
            }

            let cursor_row_i = idx_of(cursor_pt.row).filter(|i| *i < shaped.len());
            let cursor_x_local = cursor_row_i
                .map(|i| {
                    if empty && !full {
                        px(0.)
                    } else {
                        shaped[i].x_for_index(map_col(&maps[i], cursor_pt.column.min(MAX_LINE)))
                    }
                })
                .unwrap_or(char_width * cursor_pt.column as f32);
            if e.autoscroll {
                let pad = char_width * 4.;
                if cursor_x_local < e.scroll.x + pad.min(e.scroll.x) {
                    e.scroll.x = (cursor_x_local - pad).max(px(0.));
                } else if cursor_x_local + pad > e.scroll.x + text_w - px(8.) {
                    e.scroll.x = cursor_x_local + pad - text_w + px(8.);
                }
                e.autoscroll = false;
            }

            let text_origin_x = bounds.origin.x + gutter_w + if full { px(6.) } else { px(0.) };
            let text_x = text_origin_x - e.scroll.x;
            let scroll_y = e.scroll.y;
            let row_y = |row: usize| bounds.origin.y + top_pad + lh * dm.to_display(row) as f32 - scroll_y;
            let text_bounds = Bounds::new(point(bounds.origin.x + gutter_w, bounds.origin.y), size(text_w, bounds.size.height));

            let mut backgrounds = Vec::new();
            let sel = e.sel.range();
            let flash = e.flash_row.filter(|r| *r == cursor_pt.row);
            if let Some(er) = e.exec_row.filter(|r| full && idx_of(*r).is_some()) {
                backgrounds.push(fill(Bounds::new(point(bounds.origin.x, row_y(er)), size(bounds.size.width - scrollbar_w, lh)), t.warn.opacity(0.2)));
            }
            if full && sel.is_empty() && e.exec_row != Some(cursor_pt.row) {
                let y = row_y(cursor_pt.row);
                let c = if flash.is_some() { t.acw } else { t.curl };
                backgrounds.push(fill(Bounds::new(point(bounds.origin.x, y), size(bounds.size.width - scrollbar_w, lh)), c));
            }
            let mut find_marks: Vec<Range<usize>> = Vec::new();
            if let Some(f) = e.find.as_ref().filter(|_| full) {
                if !f.matches.is_empty() && last_row > first_row {
                    let vs = e.buffer.line_start(first_row);
                    let ve = e.buffer.line_end(last_row - 1);
                    let from = f.matches.partition_point(|m| m.end < vs);
                    let cur = f.current.and_then(|i| f.matches.get(i)).cloned();
                    for m in f.matches[from..].iter().take_while(|m| m.start <= ve) {
                        let color = if Some(m) == cur.as_ref() { t.warn.opacity(0.55) } else { t.warn.opacity(0.22) };
                        for (i, row) in row_list.iter().copied().enumerate() {
                            let ls = e.buffer.line_start(row);
                            let le = ls + e.buffer.line_len(row);
                            if m.end < ls || m.start > le {
                                continue;
                            }
                            let a = m.start.max(ls) - ls;
                            let b = m.end.min(le) - ls;
                            let xa = shaped[i].x_for_index(map_col(&maps[i], a.min(MAX_LINE)));
                            let xb = shaped[i].x_for_index(map_col(&maps[i], b.min(MAX_LINE)));
                            if xb > xa {
                                backgrounds.push(fill(Bounds::new(point(text_x + xa, row_y(row)), size(xb - xa, lh)), color).corner_radii(px(2.)));
                            }
                        }
                    }
                }
                find_marks = f.matches.clone();
            }
            if !sel.is_empty() {
                for (i, row) in row_list.iter().copied().enumerate() {
                    let ls = e.buffer.line_start(row);
                    let ll = e.buffer.line_len(row);
                    let le = ls + ll;
                    if sel.end < ls || sel.start > le {
                        continue;
                    }
                    let a = sel.start.max(ls) - ls;
                    let b = sel.end.min(le) - ls;
                    let xa = shaped[i].x_for_index(map_col(&maps[i], a.min(MAX_LINE)));
                    let mut xb = shaped[i].x_for_index(map_col(&maps[i], b.min(MAX_LINE)));
                    if sel.end > le {
                        xb += char_width * 0.6;
                    }
                    if xb > xa {
                        backgrounds.push(fill(Bounds::new(point(text_x + xa, row_y(row)), size(xb - xa, lh)), t.sel));
                    }
                }
            }

            let mut gutter = Vec::new();
            let mut marks = Vec::new();
            if full {
                for &row in &row_list {
                    let num: SharedString = (row + 1).to_string().into();
                    let color = if row == cursor_pt.row { t.tx2 } else { t.tx3.opacity(0.7) };
                    let l = ts.shape_line(num.clone(), fs * 0.92, &[run(num.len(), &fnt, color, None)], None);
                    let x = bounds.origin.x + gutter_w - px(22.) - l.width;
                    let y = row_y(row) + (lh - lh * 0.92) / 2.;
                    gutter.push((point(x, y), l));
                }
                for &row in &row_list {
                    let folded = e.folds.iter().any(|(s, _)| *s == row);
                    if !folded && !e.foldable.iter().any(|(s, _)| *s == row) {
                        continue;
                    }
                    let glyph: SharedString = if folded { "▸".into() } else { "▾".into() };
                    let color = if folded { t.ac } else { t.tx3.opacity(0.55) };
                    let l = ts.shape_line(glyph.clone(), fs * 0.85, &[run(glyph.len(), &fnt, color, None)], None);
                    let x = bounds.origin.x + gutter_w - px(9.);
                    let y = row_y(row) + (lh - lh * 0.85) / 2.;
                    gutter.push((point(x, y), l));
                }
                for &row in &e.breakpoints {
                    if idx_of(row).is_none() {
                        continue;
                    }
                    let d = (lh * 0.55).min(px(11.));
                    let y = row_y(row) + (lh - d) / 2.;
                    marks.push(fill(Bounds::new(point(bounds.origin.x + px(5.), y), size(d, d)), t.err).corner_radii(d / 2.));
                }
                if let Some(er) = e.exec_row.filter(|r| idx_of(*r).is_some()) {
                    let d = (lh * 0.55).min(px(11.));
                    let y = row_y(er) + (lh - d) / 2.;
                    marks.push(fill(Bounds::new(point(bounds.origin.x + px(5.) + d * 0.2, y + d * 0.2), size(d * 0.6, d * 0.6)), t.warn).corner_radii(d * 0.3));
                }
                let bar_x = bounds.origin.x + gutter_w - px(12.);
                for (row, m) in &e.git_marks {
                    if *row < first_row || *row >= last_row + 1 || dm.hidden(*row) {
                        continue;
                    }
                    let y = row_y(*row);
                    let q = match m {
                        GutterMark::Added => fill(Bounds::new(point(bar_x, y), size(px(3.), lh)), t.ok),
                        GutterMark::Modified => fill(Bounds::new(point(bar_x, y), size(px(3.), lh)), t.info),
                        GutterMark::Deleted => fill(Bounds::new(point(bar_x - px(2.), y - px(2.)), size(px(7.), px(4.))), t.err),
                    };
                    marks.push(q);
                }
                let mut seen_rows = Vec::new();
                for (r, c) in &diags {
                    let row = e.buffer.offset_to_point(r.start).row;
                    if idx_of(row).is_none() || seen_rows.contains(&row) {
                        continue;
                    }
                    seen_rows.push(row);
                    let d = px(6.);
                    marks.push(fill(Bounds::new(point(bounds.origin.x + px(8.), row_y(row) + (lh - d) / 2.), size(d, d)), *c).corner_radii(px(3.)));
                }
            }

            let mut scrollbar = Vec::new();
            let mut scrollbar_x = None;
            if full {
                let sx = bounds.origin.x + bounds.size.width - scrollbar_w;
                scrollbar_x = Some(sx);
                scrollbar.push(fill(Bounds::new(point(sx, bounds.origin.y), size(px(1.), view_h)), t.line));
                let content = total + view_h * 0.5;
                if content > view_h {
                    let h = (view_h * (view_h / content)).max(px(24.));
                    let y = bounds.origin.y + (view_h - h) * (e.scroll.y / (content - view_h)).clamp(0., 1.);
                    scrollbar.push(fill(Bounds::new(point(sx + px(3.), y), size(px(6.), h)), t.line2).corner_radii(px(3.)));
                }
                let scale = if content > px(0.) { view_h / content } else { 0. };
                for (r, c) in &diags {
                    let row = e.buffer.offset_to_point(r.start).row;
                    let y = bounds.origin.y + lh * dm.to_display(row) as f32 * scale;
                    scrollbar.push(fill(Bounds::new(point(sx + px(2.), y), size(px(8.), px(2.))), *c));
                }
                let mut last_y = None;
                for m in &find_marks {
                    let row = e.buffer.offset_to_point(m.start).row;
                    let y = bounds.origin.y + lh * dm.to_display(row) as f32 * scale;
                    if last_y.map(|ly: Pixels| (y - ly).abs() < px(1.)).unwrap_or(false) {
                        continue;
                    }
                    last_y = Some(y);
                    scrollbar.push(fill(Bounds::new(point(sx + px(7.), y), size(px(4.), px(2.))), t.warn.opacity(0.8)));
                }
                if rows > 0 {
                    let y = bounds.origin.y + lh * dm.to_display(cursor_pt.row) as f32 * scale;
                    scrollbar.push(fill(Bounds::new(point(sx + px(2.), y), size(px(8.), px(1.))), t.tx3));
                }
            }

            let mut carets = Vec::new();
            for xs in &e.extra {
                let r = xs.range();
                if !r.is_empty() {
                    for (i, row) in row_list.iter().copied().enumerate() {
                        let ls = e.buffer.line_start(row);
                        let le = ls + e.buffer.line_len(row);
                        if r.end < ls || r.start > le {
                            continue;
                        }
                        let a = r.start.max(ls) - ls;
                        let b = r.end.min(le) - ls;
                        let xa = shaped[i].x_for_index(map_col(&maps[i], a.min(MAX_LINE)));
                        let mut xb = shaped[i].x_for_index(map_col(&maps[i], b.min(MAX_LINE)));
                        if r.end > le {
                            xb += char_width * 0.6;
                        }
                        if xb > xa {
                            backgrounds.push(fill(Bounds::new(point(text_x + xa, row_y(row)), size(xb - xa, lh)), t.sel));
                        }
                    }
                }
                let hp = e.buffer.offset_to_point(xs.head);
                if let Some(i) = idx_of(hp.row).filter(|i| *i < shaped.len())
                    && focused
                    && e.cursor_visible
                {
                    let x = shaped[i].x_for_index(map_col(&maps[i], hp.column.min(MAX_LINE)));
                    carets.push(fill(Bounds::new(point(text_x + x, row_y(hp.row)), size(px(2.), lh)), t.ac));
                }
            }
            let cursor_pos = point(text_x + cursor_x_local, row_y(cursor_pt.row));
            let cursor = (focused && e.cursor_visible && cursor_row_i.is_some() && !e.read_only)
                .then(|| fill(Bounds::new(cursor_pos, size(px(2.), lh)), t.ac));

            let mut lines = Vec::new();
            for (i, row) in row_list.iter().copied().enumerate() {
                lines.push((point(text_x, row_y(row)), shaped[i].clone()));
            }

            let layout = Layout {
                bounds,
                text_x,
                line_height: lh,
                rows: row_list.clone(),
                gutter_w,
                lines: shaped,
                maps,
                char_width,
                cursor: Some(cursor_pos),
                scrollbar_x,
            };
            Prepaint { gutter, marks, backgrounds, lines, cursor, carets, scrollbar, text_bounds, layout: Some(layout) }
        })
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        p: &mut Prepaint,
        window: &mut Window,
        cx: &mut App,
    ) {
        let focus = self.editor.read(cx).focus.clone();
        window.handle_input(&focus, ElementInputHandler::new(bounds, self.editor.clone()), cx);
        let lh = self.editor.read(cx).line_height;
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            for q in p.backgrounds.drain(..) {
                window.paint_quad(q);
            }
            for (o, l) in &p.gutter {
                let _ = l.paint(*o, lh, TextAlign::Left, None, window, cx);
            }
            for q in p.marks.drain(..) {
                window.paint_quad(q);
            }
            window.with_content_mask(Some(ContentMask { bounds: p.text_bounds }), |window| {
                for (o, l) in &p.lines {
                    let _ = l.paint(*o, lh, TextAlign::Left, None, window, cx);
                }
                if let Some(c) = p.cursor.take() {
                    window.paint_quad(c);
                }
                for c in p.carets.drain(..) {
                    window.paint_quad(c);
                }
            });
            for q in p.scrollbar.drain(..) {
                window.paint_quad(q);
            }
        });
        let layout = p.layout.take();
        self.editor.update(cx, |e, _| e.layout = layout);
    }
}

fn run(len: usize, f: &gpui::Font, color: Hsla, underline: Option<(Hsla, bool)>) -> TextRun {
    TextRun {
        len,
        font: f.clone(),
        color,
        background_color: None,
        underline: underline.map(|(c, wavy)| UnderlineStyle { thickness: px(1.), color: Some(c), wavy }),
        strikethrough: None,
    }
}
