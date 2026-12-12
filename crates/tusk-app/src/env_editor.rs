use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use gpui::{
    App, AppContext, ClickEvent, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight, InteractiveElement, IntoElement, ParentElement,
    Render, ScrollHandle, StatefulInteractiveElement, Styled, Subscription, Window, div, prelude::FluentBuilder, px,
};

use crate::actions::Save;
use crate::editor::{Editor, EditorEvent};
use crate::laravel::ToolEvent;
use crate::theme::{ActiveTheme, MONO_FONT};
use crate::ui::{ButtonKind, Tone, button, chip, icon_button, icon_sized, spacer};

#[derive(Clone, Debug, PartialEq)]
pub enum Line {
    Blank,
    Comment(String),
    Var { export: bool, key: String, value: String },
}

pub fn parse(src: &str) -> Vec<Line> {
    src.lines()
        .map(|l| {
            let t = l.trim();
            if t.is_empty() {
                return Line::Blank;
            }
            if t.starts_with('#') {
                return Line::Comment(l.to_string());
            }
            let (export, rest) = match t.strip_prefix("export ") {
                Some(r) => (true, r.trim_start()),
                None => (false, t),
            };
            match rest.split_once('=') {
                Some((k, v)) if !k.trim().is_empty() && !k.contains(' ') => Line::Var { export, key: k.trim().to_string(), value: v.to_string() },
                _ => Line::Comment(l.to_string()),
            }
        })
        .collect()
}

pub fn render_lines(lines: &[Line]) -> String {
    let mut out = String::new();
    for l in lines {
        match l {
            Line::Blank => {}
            Line::Comment(c) => out.push_str(c),
            Line::Var { export, key, value } => {
                if *export {
                    out.push_str("export ");
                }
                out.push_str(key);
                out.push('=');
                out.push_str(value);
            }
        }
        out.push('\n');
    }
    out
}

pub fn is_secret(key: &str) -> bool {
    let k = key.to_ascii_uppercase();
    ["PASSWORD", "SECRET", "TOKEN", "_KEY", "PRIVATE", "DSN", "CREDENTIALS"].iter().any(|w| k.contains(w)) || k == "APP_KEY"
}

fn needs_quotes(v: &str) -> bool {
    !v.is_empty() && !(v.starts_with('"') || v.starts_with('\'')) && (v.contains(' ') || v.contains('#'))
}

struct Row {
    key: String,
    export: bool,
    original: String,
    editor: Entity<Editor>,
    revealed: bool,
}

enum Item {
    Blank,
    Comment(String),
    Var(usize),
}

pub struct EnvView {
    focus: FocusHandle,
    root: PathBuf,
    file: PathBuf,
    files: Vec<PathBuf>,
    items: Vec<Item>,
    rows: Vec<Row>,
    deleted: HashSet<String>,
    filter: Entity<Editor>,
    new_key: Entity<Editor>,
    new_value: Entity<Editor>,
    reference: HashMap<String, String>,
    scroll: ScrollHandle,
    error: Option<String>,
    _subs: Vec<Subscription>,
}

impl EventEmitter<ToolEvent> for EnvView {}

impl Focusable for EnvView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

fn env_files(root: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(root)
        .map(|rd| {
            rd.flatten()
                .map(|e| e.path())
                .filter(|p| p.is_file() && p.file_name().is_some_and(|n| n.to_string_lossy().starts_with(".env")))
                .collect()
        })
        .unwrap_or_default();
    v.sort_by_key(|p| {
        let n = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        (n != ".env", n)
    });
    v
}

impl EnvView {
    pub fn new(root: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let filter = cx.new(|cx| Editor::single_line("Filter variables", cx));
        let new_key = cx.new(|cx| Editor::single_line("NEW_KEY", cx));
        let new_value = cx.new(|cx| Editor::single_line("value", cx));
        let subs = vec![
            cx.subscribe_in(&filter, window, |_, _, ev: &EditorEvent, _, cx| {
                if matches!(ev, EditorEvent::Edited) {
                    cx.notify()
                }
            }),
            cx.subscribe_in(&new_key, window, |v, _, ev: &EditorEvent, window, cx| match ev {
                EditorEvent::Submit => v.add_new(window, cx),
                EditorEvent::Edited => cx.notify(),
                _ => {}
            }),
            cx.subscribe_in(&new_value, window, |v, _, ev: &EditorEvent, window, cx| {
                if matches!(ev, EditorEvent::Submit) {
                    v.add_new(window, cx)
                }
            }),
        ];
        let files = env_files(&root);
        let file = files.first().cloned().unwrap_or_else(|| root.join(".env"));
        let mut v = Self {
            focus: cx.focus_handle(),
            root,
            file,
            files,
            items: Vec::new(),
            rows: Vec::new(),
            deleted: HashSet::new(),
            filter,
            new_key,
            new_value,
            reference: HashMap::new(),
            scroll: ScrollHandle::new(),
            error: None,
            _subs: subs,
        };
        v.load(window, cx);
        v
    }

    fn load(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let src = std::fs::read_to_string(&self.file).unwrap_or_default();
        self.items.clear();
        self.rows.clear();
        self.deleted.clear();
        self.error = None;
        for l in parse(&src) {
            match l {
                Line::Blank => self.items.push(Item::Blank),
                Line::Comment(c) => self.items.push(Item::Comment(c)),
                Line::Var { export, key, value } => {
                    let idx = self.push_row(key, export, value, window, cx);
                    self.items.push(Item::Var(idx));
                }
            }
        }
        let is_example = self.file.file_name().is_some_and(|n| n == ".env.example");
        let reference_file = if is_example { self.root.join(".env") } else { self.root.join(".env.example") };
        self.reference = std::fs::read_to_string(reference_file)
            .map(|s| {
                parse(&s)
                    .into_iter()
                    .filter_map(|l| match l {
                        Line::Var { key, value, .. } => Some((key, value)),
                        _ => None,
                    })
                    .collect()
            })
            .unwrap_or_default();
        cx.notify();
    }

    fn push_row(&mut self, key: String, export: bool, value: String, window: &mut Window, cx: &mut Context<Self>) -> usize {
        let editor = cx.new(|cx| {
            let mut e = Editor::single_line("empty", cx);
            e.set_text(&value, cx);
            e
        });
        let sub = cx.subscribe_in(&editor, window, |v, _, ev: &EditorEvent, window, cx| match ev {
            EditorEvent::Edited => cx.notify(),
            EditorEvent::Submit => v.save(window, cx),
            _ => {}
        });
        self._subs.push(sub);
        self.rows.push(Row { revealed: !is_secret(&key), key, export, original: value, editor });
        self.rows.len() - 1
    }

    fn value(&self, r: &Row, cx: &App) -> String {
        r.editor.read(cx).text().to_string()
    }

    fn dirty(&self, cx: &App) -> bool {
        !self.deleted.is_empty() || self.rows.iter().any(|r| !self.deleted.contains(&r.key) && self.value(r, cx) != r.original)
    }

    fn lines(&self, cx: &App) -> Vec<Line> {
        let mut out = Vec::new();
        for it in &self.items {
            match it {
                Item::Blank => out.push(Line::Blank),
                Item::Comment(c) => out.push(Line::Comment(c.clone())),
                Item::Var(i) => {
                    let r = &self.rows[*i];
                    if self.deleted.contains(&r.key) {
                        continue;
                    }
                    let mut v = self.value(r, cx);
                    if needs_quotes(&v) {
                        v = format!("\"{}\"", v.replace('"', "\\\""));
                    }
                    out.push(Line::Var { export: r.export, key: r.key.clone(), value: v });
                }
            }
        }
        out
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = render_lines(&self.lines(cx));
        match std::fs::write(&self.file, text) {
            Ok(()) => {
                let name = self.file.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                cx.emit(ToolEvent::Status(format!("Saved {name}")));
                cx.emit(ToolEvent::FilesChanged);
                self.load(window, cx);
            }
            Err(e) => self.error = Some(format!("Could not save: {e}")),
        }
        cx.notify();
    }

    fn add_var(&mut self, key: String, value: String, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(r) = self.rows.iter().position(|r| r.key == key) {
            self.deleted.remove(&key);
            self.rows[r].editor.update(cx, |e, cx| e.set_text(&value, cx));
            return;
        }
        let prefix = key.split('_').next().unwrap_or("").to_string();
        let after = self.items.iter().rposition(|it| matches!(it, Item::Var(i) if self.rows[*i].key.split('_').next() == Some(prefix.as_str())));
        let idx = self.push_row(key, false, String::new(), window, cx);
        self.rows[idx].editor.update(cx, |e, cx| e.set_text(&value, cx));
        match after {
            Some(p) => self.items.insert(p + 1, Item::Var(idx)),
            None => {
                if !matches!(self.items.last(), Some(Item::Blank) | None) {
                    self.items.push(Item::Blank);
                }
                self.items.push(Item::Var(idx));
            }
        }
        cx.notify();
    }

    fn add_new(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let key = self.new_key.read(cx).text().trim().to_ascii_uppercase().replace([' ', '-'], "_");
        if key.is_empty() || !key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') || key.starts_with(|c: char| c.is_ascii_digit()) {
            self.error = Some("Variable names may only contain A–Z, 0–9 and _".into());
            cx.notify();
            return;
        }
        let value = self.new_value.read(cx).text().to_string();
        self.add_var(key, value, window, cx);
        self.new_key.update(cx, |e, cx| e.set_text("", cx));
        self.new_value.update(cx, |e, cx| e.set_text("", cx));
        self.error = None;
        let f = self.new_key.read(cx).focus.clone();
        window.focus(&f, cx);
    }

    fn switch_file(&mut self, file: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if self.dirty(cx) {
            self.error = Some("Save or revert changes before switching files".into());
            cx.notify();
            return;
        }
        self.file = file;
        self.load(window, cx);
    }
}

impl Render for EnvView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.theme().clone();
        let dirty = self.dirty(cx);
        let q = self.filter.read(cx).text().to_ascii_lowercase();
        let file_name = self.file.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        let is_example = file_name == ".env.example";
        let mut header = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.))
            .h(px(44.))
            .px(px(14.))
            .border_b_1()
            .border_color(t.line)
            .child(icon_sized("key", 16., t.ac))
            .child(div().text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).mr(px(6.)).child("Environment"));
        for (i, f) in self.files.iter().enumerate() {
            let n = f.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
            let on = *f == self.file;
            let fp = f.clone();
            header = header.child(
                div()
                    .id(("env-file", i))
                    .h(px(26.))
                    .px(px(9.))
                    .flex()
                    .items_center()
                    .rounded(px(6.))
                    .cursor_pointer()
                    .font_family(MONO_FONT)
                    .text_size(px(12.))
                    .text_color(if on { t.tx } else { t.tx3 })
                    .when(on, |d| d.bg(t.bg4))
                    .hover(|s| s.text_color(t.tx))
                    .on_click(cx.listener(move |v, _: &ClickEvent, window, cx| v.switch_file(fp.clone(), window, cx)))
                    .child(n),
            );
        }
        let path = self.file.clone();
        header = header
            .child(spacer())
            .child(div().w(px(200.)).h(px(28.)).px(px(8.)).flex().items_center().rounded(px(6.)).bg(t.bg3).border_1().border_color(t.line2).child(self.filter.clone()))
            .child(button("env-text", "Open as text", ButtonKind::Ghost, true, cx).on_click(cx.listener(move |_, _: &ClickEvent, _, cx| cx.emit(ToolEvent::OpenFile(path.clone())))))
            .when(dirty, |d| {
                d.child(button("env-revert", "Revert", ButtonKind::Default, true, cx).on_click(cx.listener(|v, _: &ClickEvent, window, cx| v.load(window, cx))))
            })
            .child(
                button("env-save", "Save  ⌘S", if dirty { ButtonKind::Primary } else { ButtonKind::Default }, true, cx)
                    .on_click(cx.listener(|v, _: &ClickEvent, window, cx| v.save(window, cx))),
            );

        let mut list = div().id("env-list").flex().flex_col().flex_1().min_h_0().overflow_y_scroll().track_scroll(&self.scroll).py(px(6.));
        if let Some(e) = &self.error {
            list = list.child(div().mx(px(14.)).my(px(6.)).px(px(10.)).py(px(6.)).rounded(px(6.)).bg(t.err.opacity(0.1)).text_color(t.err).text_size(px(12.5)).child(e.clone()));
        }
        let present: HashSet<&str> = self.rows.iter().filter(|r| !self.deleted.contains(&r.key)).map(|r| r.key.as_str()).collect();
        for it in &self.items {
            match it {
                Item::Blank if q.is_empty() => list = list.child(div().h(px(10.))),
                Item::Comment(c) if q.is_empty() => {
                    list = list.child(div().px(px(16.)).py(px(3.)).font_family(MONO_FONT).text_size(px(12.)).text_color(t.tx3).child(c.clone()))
                }
                Item::Var(i) => {
                    let i = *i;
                    let r = &self.rows[i];
                    if self.deleted.contains(&r.key) || (!q.is_empty() && !r.key.to_ascii_lowercase().contains(&q)) {
                        continue;
                    }
                    let changed = self.value(r, cx) != r.original;
                    let secret = is_secret(&r.key);
                    let missing_ref = !self.reference.is_empty() && !self.reference.contains_key(&r.key);
                    let value_el = if r.revealed {
                        div().flex_1().min_w_0().h(px(26.)).px(px(8.)).flex().items_center().rounded(px(5.)).bg(t.bg2).border_1().border_color(if changed { t.ac } else { t.line }).child(r.editor.clone())
                    } else {
                        div().flex_1().min_w_0().h(px(26.)).px(px(8.)).flex().items_center().rounded(px(5.)).bg(t.bg2).border_1().border_color(t.line).font_family(MONO_FONT).text_size(px(12.5)).text_color(t.tx3).child(if self.value(r, cx).is_empty() { "empty".to_string() } else { "••••••••••••".to_string() })
                    };
                    list = list.child(
                        div()
                            .id(("env-row", i))
                            .group("env-row")
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .px(px(14.))
                            .py(px(2.))
                            .hover(|s| s.bg(t.bg2))
                            .child(div().w(px(6.)).h(px(6.)).flex_none().rounded_full().when(changed, |d| d.bg(t.ac)))
                            .child(div().w(px(260.)).flex_none().font_family(MONO_FONT).text_size(px(12.5)).text_color(t.tx).overflow_hidden().whitespace_nowrap().child(r.key.clone()))
                            .child(value_el)
                            .when(missing_ref, |d| d.child(chip(if is_example { "not in .env" } else { "not in .env.example" }, Tone::Neutral, cx)))
                            .when(secret, |d| {
                                d.child(icon_button(("env-eye", i), if r.revealed { "lock" } else { "eye" }, cx).on_click(cx.listener(move |v, _: &ClickEvent, _, cx| {
                                    v.rows[i].revealed = !v.rows[i].revealed;
                                    cx.notify();
                                })))
                            })
                            .child(div().invisible().group_hover("env-row", |s| s.visible()).child(icon_button(("env-del", i), "trash", cx).on_click(cx.listener(move |v, _: &ClickEvent, _, cx| {
                                let k = v.rows[i].key.clone();
                                v.deleted.insert(k);
                                cx.notify();
                            })))),
                    );
                }
                _ => {}
            }
        }
        list = list.child(
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .px(px(14.))
                .pt(px(12.))
                .pb(px(6.))
                .child(div().w(px(6.)).flex_none())
                .child(div().w(px(260.)).flex_none().h(px(26.)).px(px(8.)).flex().items_center().rounded(px(5.)).bg(t.bg2).border_1().border_color(t.line2).font_family(MONO_FONT).child(self.new_key.clone()))
                .child(div().flex_1().h(px(26.)).px(px(8.)).flex().items_center().rounded(px(5.)).bg(t.bg2).border_1().border_color(t.line2).child(self.new_value.clone()))
                .child(button("env-add", "Add", ButtonKind::Default, true, cx).on_click(cx.listener(|v, _: &ClickEvent, window, cx| v.add_new(window, cx)))),
        );
        let mut missing: Vec<(&String, &String)> = self.reference.iter().filter(|(k, _)| !present.contains(k.as_str())).collect();
        missing.sort();
        if !missing.is_empty() && !is_example {
            list = list.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .px(px(14.))
                    .pt(px(16.))
                    .pb(px(6.))
                    .text_size(px(11.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(t.tx3)
                    .child(icon_sized("warn", 13., t.warn))
                    .child(format!("{} VARIABLES FROM .env.example ARE MISSING HERE", missing.len())),
            );
            for (n, (k, v)) in missing.into_iter().enumerate() {
                let (k2, v2) = (k.clone(), v.clone());
                list = list.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .px(px(14.))
                        .py(px(3.))
                        .child(div().w(px(6.)).flex_none())
                        .child(div().w(px(260.)).flex_none().font_family(MONO_FONT).text_size(px(12.5)).text_color(t.tx2).child(k.clone()))
                        .child(div().flex_1().min_w_0().font_family(MONO_FONT).text_size(px(12.5)).text_color(t.tx3).overflow_hidden().whitespace_nowrap().child(if is_secret(k) && !v.is_empty() { "••••••".to_string() } else { v.clone() }))
                        .child(button(("env-add-missing", n), "Add", ButtonKind::Ghost, true, cx).on_click(cx.listener(move |view, _: &ClickEvent, window, cx| view.add_var(k2.clone(), v2.clone(), window, cx)))),
                );
            }
        }
        div()
            .id("env-view")
            .key_context("EnvView")
            .track_focus(&self.focus)
            .on_action(cx.listener(|v, _: &Save, window, cx| v.save(window, cx)))
            .flex()
            .flex_col()
            .size_full()
            .bg(t.bg)
            .child(header)
            .child(list)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrips_env_files() {
        let src = "# App\nAPP_NAME=Tusk\nexport APP_ENV=local\n\nDB_PASSWORD=\"s3 cret\"\n";
        let lines = parse(src);
        assert_eq!(lines[1], Line::Var { export: false, key: "APP_NAME".into(), value: "Tusk".into() });
        assert_eq!(lines[2], Line::Var { export: true, key: "APP_ENV".into(), value: "local".into() });
        assert_eq!(render_lines(&lines), src);
        assert!(is_secret("DB_PASSWORD") && is_secret("APP_KEY") && !is_secret("APP_NAME"));
        assert!(needs_quotes("a b") && !needs_quotes("\"a b\"") && !needs_quotes("ab"));
    }
}
