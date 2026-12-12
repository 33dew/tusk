use std::ops::Range;

use gpui::{
    AnyElement, AppContext, Context, Entity, InteractiveElement, IntoElement, MouseButton, ParentElement, StatefulInteractiveElement, Styled,
    Subscription, Window, div, prelude::FluentBuilder, px,
};
use tusk_text::{EditKind, Selection};
use regex::Regex;

use super::{Editor, EditorEvent};
use crate::actions::*;
use crate::theme::{ActiveTheme, MONO_FONT};
use crate::ui::icon_sized;

const MAX_MATCHES: usize = 20_000;

pub struct FindState {
    pub query: Entity<Editor>,
    pub replace: Entity<Editor>,
    pub show_replace: bool,
    pub case: bool,
    pub word: bool,
    pub regex: bool,
    pub matches: Vec<Range<usize>>,
    pub current: Option<usize>,
    pub error: bool,
    re: Option<Regex>,
    _subs: Vec<Subscription>,
}

pub fn build_regex(query: &str, case: bool, word: bool, regex: bool) -> Result<Regex, regex::Error> {
    let mut pat = if regex { query.to_string() } else { regex::escape(query) };
    if word {
        pat = format!(r"\b(?:{pat})\b");
    }
    if !case {
        pat = format!("(?i){pat}");
    }
    pat = format!("(?m){pat}");
    Regex::new(&pat)
}

pub fn find_all(re: &Regex, text: &str) -> Vec<Range<usize>> {
    re.find_iter(text).filter(|m| !m.is_empty()).take(MAX_MATCHES).map(|m| m.range()).collect()
}

pub fn expand_replacement(re: &Regex, text: &str, m: &Range<usize>, rep: &str, regex: bool) -> String {
    if !regex {
        return rep.to_string();
    }
    match re.captures_at(text, m.start) {
        Some(caps) if caps.get(0).map(|c| c.range()) == Some(m.clone()) => {
            let mut out = String::new();
            caps.expand(&rep.replace("\\n", "\n").replace("\\t", "\t"), &mut out);
            out
        }
        _ => rep.to_string(),
    }
}

impl Editor {
    pub fn open_find(&mut self, replace: bool, window: &mut Window, cx: &mut Context<Self>) {
        let seed = {
            let r = self.sel.range();
            let s = if r.is_empty() { String::new() } else { self.buffer.slice(r) };
            (!s.is_empty() && !s.contains('\n')).then_some(s)
        };
        if self.find.is_none() {
            let query = cx.new(|cx| Editor::single_line("Find", cx));
            let rep = cx.new(|cx| Editor::single_line("Replace", cx));
            let s1 = cx.subscribe_in(&query, window, |this, _, ev: &EditorEvent, window, cx| match ev {
                EditorEvent::Edited => this.on_query_changed(cx),
                EditorEvent::Submit | EditorEvent::Down => this.find_step(true, cx),
                EditorEvent::Up => this.find_step(false, cx),
                EditorEvent::Cancel => this.close_find(window, cx),
                _ => {}
            });
            let s2 = cx.subscribe_in(&rep, window, |this, _, ev: &EditorEvent, window, cx| match ev {
                EditorEvent::Submit => this.replace_next(cx),
                EditorEvent::Cancel => this.close_find(window, cx),
                _ => {}
            });
            self.find = Some(FindState {
                query,
                replace: rep,
                show_replace: replace,
                case: false,
                word: false,
                regex: false,
                matches: Vec::new(),
                current: None,
                error: false,
                re: None,
                _subs: vec![s1, s2],
            });
        }
        let f = self.find.as_mut().unwrap();
        if replace {
            f.show_replace = true;
        }
        let query = f.query.clone();
        if let Some(s) = seed {
            let s = if f.regex { regex::escape(&s) } else { s };
            query.update(cx, |q, cx| q.set_text(&s, cx));
        }
        query.update(cx, |q, cx| {
            let len = q.text().len();
            q.select_range(0..len, cx);
            q.flash_row = None;
        });
        let focus = if replace && !query.read(cx).text().is_empty() {
            self.find.as_ref().unwrap().replace.read(cx).focus.clone()
        } else {
            query.read(cx).focus.clone()
        };
        window.focus(&focus, cx);
        self.recompute_find(cx);
        let start = self.sel.start();
        self.pick_from(start);
        cx.notify();
    }

    pub fn close_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.find.take().is_some() {
            window.focus(&self.focus, cx);
            cx.notify();
        }
    }

    pub(super) fn recompute_find(&mut self, cx: &Context<Self>) {
        let text = self.text.clone();
        let Some(f) = self.find.as_mut() else { return };
        let q = f.query.read(cx).text();
        f.matches.clear();
        f.error = false;
        f.re = None;
        if q.is_empty() {
            f.current = None;
            return;
        }
        match build_regex(&q, f.case, f.word, f.regex) {
            Ok(re) => {
                f.matches = find_all(&re, &text);
                f.re = Some(re);
            }
            Err(_) => f.error = true,
        }
        let head = self.sel.start();
        let f = self.find.as_mut().unwrap();
        f.current = f.matches.iter().position(|m| m.start >= head).or(if f.matches.is_empty() { None } else { Some(0) });
    }

    fn pick_from(&mut self, from: usize) {
        if let Some(f) = self.find.as_mut() {
            f.current = f.matches.iter().position(|m| m.start >= from).or(if f.matches.is_empty() { None } else { Some(0) });
        }
    }

    fn select_current(&mut self, cx: &mut Context<Self>) {
        let Some(m) = self.find.as_ref().and_then(|f| f.current.and_then(|i| f.matches.get(i).cloned())) else {
            cx.notify();
            return;
        };
        let row = self.buffer.offset_to_point(m.start).row;
        self.set_sel(Selection::new(m.start, m.end), cx);
        if let Some(l) = &self.layout {
            let top = self.scroll.y;
            let h = l.bounds.size.height;
            let y = self.line_height * row as f32;
            if y < top + self.line_height * 3. || y > top + h - self.line_height * 4. {
                self.center_on_row(row);
            }
        }
    }

    pub fn on_query_changed(&mut self, cx: &mut Context<Self>) {
        let anchor = self.sel.start();
        self.recompute_find(cx);
        self.pick_from(anchor);
        self.select_current(cx);
    }

    pub fn find_step(&mut self, forward: bool, cx: &mut Context<Self>) {
        let sel = self.sel.range();
        let Some(f) = self.find.as_mut() else { return };
        if f.matches.is_empty() {
            return;
        }
        let n = f.matches.len();
        let next = if forward {
            f.matches.iter().position(|m| m.start > sel.start || (m.start == sel.start && m.end != sel.end && sel.is_empty())).unwrap_or(0)
        } else {
            f.matches.iter().rposition(|m| m.start < sel.start).unwrap_or(n - 1)
        };
        f.current = Some(next);
        self.select_current(cx);
    }

    fn current_selected(&self) -> Option<Range<usize>> {
        let f = self.find.as_ref()?;
        let m = f.matches.get(f.current?)?.clone();
        (self.sel.range() == m).then_some(m)
    }

    pub fn replace_next(&mut self, cx: &mut Context<Self>) {
        if self.read_only {
            return;
        }
        let Some(m) = self.current_selected() else {
            self.find_step(true, cx);
            return;
        };
        let f = self.find.as_ref().unwrap();
        let (Some(re), rep, regex) = (f.re.clone(), f.replace.read(cx).text(), f.regex) else { return };
        let new = expand_replacement(&re, &self.text, &m, &rep, regex);
        let end = m.start + new.len();
        self.replace_with_sel(vec![(m.clone(), new)], Selection::caret(end), EditKind::Other, cx);
        self.pick_from(end);
        self.select_current(cx);
    }

    pub fn replace_all(&mut self, cx: &mut Context<Self>) {
        if self.read_only {
            return;
        }
        let Some(f) = self.find.as_ref() else { return };
        let Some(re) = f.re.clone() else { return };
        if f.matches.is_empty() {
            return;
        }
        let rep = f.replace.read(cx).text();
        let changes: Vec<(Range<usize>, String)> =
            f.matches.iter().map(|m| (m.clone(), expand_replacement(&re, &self.text, m, &rep, f.regex))).collect();
        let n = changes.len();
        let caret = self.sel.head;
        self.replace_with_sel(changes, Selection::caret(caret), EditKind::Other, cx);
        cx.emit(EditorEvent::Status(format!("Replaced {n} occurrence{}", if n == 1 { "" } else { "s" })));
    }

    fn toggle_opt(&mut self, which: u8, cx: &mut Context<Self>) {
        if let Some(f) = self.find.as_mut() {
            match which {
                0 => f.case = !f.case,
                1 => f.word = !f.word,
                _ => f.regex = !f.regex,
            }
        }
        self.on_query_changed(cx);
    }

    pub(super) fn find_on_action_find(&mut self, _: &Find, window: &mut Window, cx: &mut Context<Self>) {
        self.open_find(false, window, cx);
    }

    pub(super) fn find_on_action_replace(&mut self, _: &FindReplace, window: &mut Window, cx: &mut Context<Self>) {
        self.open_find(true, window, cx);
    }

    pub(super) fn find_on_action_next(&mut self, _: &FindNext, window: &mut Window, cx: &mut Context<Self>) {
        if self.find.is_none() {
            self.open_find(false, window, cx);
            window.focus(&self.focus, cx);
        }
        self.find_step(true, cx);
    }

    pub(super) fn find_on_action_prev(&mut self, _: &FindPrev, window: &mut Window, cx: &mut Context<Self>) {
        if self.find.is_none() {
            self.open_find(false, window, cx);
            window.focus(&self.focus, cx);
        }
        self.find_step(false, cx);
    }

    pub(super) fn find_on_action_close(&mut self, _: &CloseFind, window: &mut Window, cx: &mut Context<Self>) {
        self.close_find(window, cx);
    }

    pub(super) fn find_on_action_replace_next(&mut self, _: &ReplaceNext, _: &mut Window, cx: &mut Context<Self>) {
        self.replace_next(cx);
    }

    pub(super) fn find_on_action_replace_all(&mut self, _: &ReplaceAll, _: &mut Window, cx: &mut Context<Self>) {
        self.replace_all(cx);
    }

    pub(super) fn render_find(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let f = self.find.as_ref()?;
        let t = cx.theme().clone();
        let has_query = !f.query.read(cx).text().is_empty();
        let count = if f.error {
            "Bad regex".to_string()
        } else if !has_query {
            String::new()
        } else if f.matches.is_empty() {
            "No results".to_string()
        } else {
            let cur = self.current_selected().and(f.current).map(|i| (i + 1).to_string()).unwrap_or_else(|| "?".into());
            format!("{cur}/{}{}", f.matches.len(), if f.matches.len() >= MAX_MATCHES { "+" } else { "" })
        };
        let bad = f.error || (has_query && f.matches.is_empty());
        let toggle = |id: &'static str, label: &'static str, on: bool, which: u8, cx: &mut Context<Self>| {
            div()
                .id(id)
                .px(px(5.))
                .h(px(20.))
                .flex()
                .items_center()
                .rounded(px(4.))
                .font_family(MONO_FONT)
                .text_size(px(11.))
                .text_color(if on { t.ac_tx } else { t.tx2 })
                .when(on, |d| d.bg(t.ac))
                .when(!on, |d| d.hover(|s| s.bg(t.bg4)))
                .cursor_pointer()
                .child(label)
                .on_click(cx.listener(move |e, _, _, cx| e.toggle_opt(which, cx)))
        };
        let btn = |id: &'static str, icon: &'static str, cx: &mut Context<Self>, f: fn(&mut Editor, &mut Context<Editor>)| {
            div()
                .id(id)
                .size(px(22.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(4.))
                .hover(|s| s.bg(t.bg4))
                .cursor_pointer()
                .child(icon_sized(icon, 13., t.tx2))
                .on_click(cx.listener(move |e, _, _, cx| f(e, cx)))
        };
        let text_btn = |id: &'static str, label: &'static str, enabled: bool, cx: &mut Context<Self>, f: fn(&mut Editor, &mut Context<Editor>)| {
            div()
                .id(id)
                .px(px(8.))
                .h(px(22.))
                .flex()
                .items_center()
                .rounded(px(4.))
                .border_1()
                .border_color(t.line2)
                .text_size(px(11.5))
                .text_color(if enabled { t.tx } else { t.tx3 })
                .when(enabled, |d| d.hover(|s| s.bg(t.bg4)).cursor_pointer())
                .child(label)
                .when(enabled, |d| d.on_click(cx.listener(move |e, _, _, cx| f(e, cx))))
        };
        let input = |id: &'static str, ctx: &'static str, e: Entity<Editor>, red: bool| {
            div()
                .id(id)
                .key_context(ctx)
                .flex_1()
                .min_w(px(80.))
                .h(px(24.))
                .px(px(6.))
                .flex()
                .items_center()
                .rounded(px(4.))
                .bg(t.bg)
                .border_1()
                .border_color(if red { t.err } else { t.line2 })
                .overflow_hidden()
                .child(e)
        };
        let show_replace = f.show_replace;
        let can_replace = !f.matches.is_empty() && !self.read_only;
        let row1 = div()
            .flex()
            .items_center()
            .gap(px(4.))
            .child(
                div()
                    .id("find-expand")
                    .size(px(20.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(4.))
                    .hover(|s| s.bg(t.bg4))
                    .cursor_pointer()
                    .child(icon_sized(if show_replace { "chevd" } else { "chevr" }, 12., t.tx2))
                    .on_click(cx.listener(|e, _, _, cx| {
                        if let Some(f) = e.find.as_mut() {
                            f.show_replace = !f.show_replace;
                        }
                        cx.notify();
                    })),
            )
            .child(input("find-q", "FindQuery", f.query.clone(), bad))
            .child(toggle("find-case", "Aa", f.case, 0, cx))
            .child(toggle("find-word", "W", f.word, 1, cx))
            .child(toggle("find-re", ".*", f.regex, 2, cx))
            .child(
                div()
                    .min_w(px(62.))
                    .px(px(4.))
                    .flex()
                    .justify_center()
                    .text_size(px(11.))
                    .text_color(if bad { t.err } else { t.tx3 })
                    .child(count),
            )
            .child(btn("find-prev", "chevu", cx, |e, cx| e.find_step(false, cx)))
            .child(btn("find-next", "chevd", cx, |e, cx| e.find_step(true, cx)))
            .child(
                div()
                    .id("find-close")
                    .size(px(22.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(4.))
                    .hover(|s| s.bg(t.bg4))
                    .cursor_pointer()
                    .child(icon_sized("x", 13., t.tx2))
                    .on_click(cx.listener(|e, _, window, cx| e.close_find(window, cx))),
            );
        let row2 = show_replace.then(|| {
            div()
                .flex()
                .items_center()
                .gap(px(4.))
                .pl(px(24.))
                .child(input("find-r", "FindReplace", f.replace.clone(), false))
                .child(text_btn("find-rep1", "Replace", can_replace, cx, |e, cx| e.replace_next(cx)))
                .child(text_btn("find-repall", "All", can_replace, cx, |e, cx| e.replace_all(cx)))
        });
        Some(
            div()
                .id("find-bar")
                .key_context("FindBar")
                .absolute()
                .top(px(6.))
                .right(px(22.))
                .w(px(470.))
                .p(px(6.))
                .flex()
                .flex_col()
                .gap(px(5.))
                .bg(t.bg3)
                .border_1()
                .border_color(t.line2)
                .rounded(px(7.))
                .shadow_lg()
                .cursor_default()
                .occlude()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_mouse_move(|_, _, cx| cx.stop_propagation())
                .on_scroll(|_, _, cx| cx.stop_propagation())
                .child(row1)
                .children(row2)
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_case_insensitive() {
        let re = build_regex("foo", false, false, false).unwrap();
        assert_eq!(find_all(&re, "Foo foo food"), vec![0..3, 4..7, 8..11]);
    }

    #[test]
    fn whole_word_and_escape() {
        let re = build_regex("a.b", true, true, false).unwrap();
        assert_eq!(find_all(&re, "a.b axb a.bc"), vec![0..3]);
    }

    #[test]
    fn regex_groups() {
        let text = "$user->name; $order->id;";
        let re = build_regex(r"\$(\w+)->(\w+)", true, false, true).unwrap();
        let ms = find_all(&re, text);
        assert_eq!(ms.len(), 2);
        assert_eq!(expand_replacement(&re, text, &ms[1], "$2 of $1", true), "id of order");
    }

    #[test]
    fn bad_regex() {
        assert!(build_regex("(", true, false, true).is_err());
    }
}
