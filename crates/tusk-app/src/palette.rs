use std::path::PathBuf;
use std::sync::{Arc, RwLock};

use gpui::{
    Action, App, AppContext, ClickEvent, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight, InteractiveElement, IntoElement,
    ParentElement, Render, ScrollStrategy, SharedString, StatefulInteractiveElement, Styled, Subscription, UniformListScrollHandle, Window,
    div, prelude::FluentBuilder, px, uniform_list,
};
use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher, Utf32Str};
use tusk_php::{Index, SymbolKind};

use crate::editor::{Editor, EditorEvent};
use crate::theme::{ActiveTheme, MONO_FONT};
use crate::ui::{icon_sized, kbd, sym_badge};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PaletteMode {
    Everywhere,
    Files,
    Actions,
    Symbols,
    Line,
    Branches,
}

pub struct ActionEntry {
    pub label: &'static str,
    pub keys: &'static str,
    pub action: Box<dyn Action>,
}

impl ActionEntry {
    pub fn new(label: &'static str, keys: &'static str, action: impl Action) -> Self {
        Self { label, keys, action: Box::new(action) }
    }
}

#[derive(Clone)]
pub enum Choice {
    File(PathBuf),
    Action(usize),
    Symbol { path: PathBuf, range: std::ops::Range<usize> },
    Line(usize, usize),
    Branch(String),
}

#[derive(Clone)]
struct Item {
    label: String,
    detail: String,
    badge: Option<(&'static str, Kind)>,
    keys: Option<SharedString>,
    hits: Vec<u32>,
    choice: Choice,
}

#[derive(Clone, Copy)]
enum Kind {
    Class,
    Method,
    Function,
    Const,
    Prop,
    File,
    Action,
    Branch,
}

pub enum PaletteEvent {
    Dismiss,
    Confirm(Choice),
}

pub struct Palette {
    pub mode: PaletteMode,
    input: Entity<Editor>,
    root: PathBuf,
    files: Arc<Vec<String>>,
    recent: Vec<String>,
    actions: std::rc::Rc<Vec<ActionEntry>>,
    index: Arc<RwLock<Index>>,
    branches: Vec<String>,
    current_branch: Option<String>,
    line_count: usize,
    items: Vec<Item>,
    selected: usize,
    scroll: UniformListScrollHandle,
    _sub: Subscription,
}

impl EventEmitter<PaletteEvent> for Palette {}

impl Focusable for Palette {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.input.read(cx).focus.clone()
    }
}

pub struct PaletteInit {
    pub mode: PaletteMode,
    pub root: PathBuf,
    pub files: Arc<Vec<String>>,
    pub recent: Vec<String>,
    pub actions: std::rc::Rc<Vec<ActionEntry>>,
    pub index: Arc<RwLock<Index>>,
    pub branches: Vec<String>,
    pub current_branch: Option<String>,
    pub line_count: usize,
    pub initial: String,
}

fn score(pattern: &Pattern, matcher: &mut Matcher, hay: &str, buf: &mut Vec<char>, idx: &mut Vec<u32>) -> Option<u32> {
    buf.clear();
    idx.clear();
    let s = pattern.indices(Utf32Str::new(hay, buf), matcher, idx)?;
    idx.sort_unstable();
    idx.dedup();
    Some(s)
}

impl Palette {
    pub fn new(init: PaletteInit, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let placeholder = match init.mode {
            PaletteMode::Everywhere => "Search files, classes, actions",
            PaletteMode::Files => "Go to file",
            PaletteMode::Actions => "Run an action",
            PaletteMode::Symbols => "Go to class, method or function",
            PaletteMode::Line => "Line number, or line:column",
            PaletteMode::Branches => "Switch branch, or type a new name",
        };
        let input = cx.new(|cx| {
            let mut e = Editor::single_line(placeholder, cx);
            e.font_size = px(14.);
            e.line_height = px(22.);
            e
        });
        if !init.initial.is_empty() {
            input.update(cx, |e, cx| e.set_text(&init.initial, cx));
        }
        let sub = cx.subscribe_in(&input, window, |this, _, ev: &EditorEvent, _window, cx| match ev {
            EditorEvent::Edited => {
                this.refilter(cx);
                cx.notify();
            }
            EditorEvent::Up => this.move_sel(-1, cx),
            EditorEvent::Down => this.move_sel(1, cx),
            EditorEvent::Submit => this.confirm(this.selected, cx),
            EditorEvent::Cancel => cx.emit(PaletteEvent::Dismiss),
            _ => {}
        });
        let mut p = Self {
            mode: init.mode,
            input,
            root: init.root,
            files: init.files,
            recent: init.recent,
            actions: init.actions,
            index: init.index,
            branches: init.branches,
            current_branch: init.current_branch,
            line_count: init.line_count,
            items: Vec::new(),
            selected: 0,
            scroll: UniformListScrollHandle::new(),
            _sub: sub,
        };
        p.refilter(cx);
        p
    }

    fn move_sel(&mut self, d: isize, cx: &mut Context<Self>) {
        if self.items.is_empty() {
            return;
        }
        let n = self.items.len() as isize;
        self.selected = ((self.selected as isize + d).rem_euclid(n)) as usize;
        self.scroll.scroll_to_item(self.selected, ScrollStrategy::Center);
        cx.notify();
    }

    fn confirm(&mut self, i: usize, cx: &mut Context<Self>) {
        if let Some(it) = self.items.get(i) {
            cx.emit(PaletteEvent::Confirm(it.choice.clone()));
        }
    }

    fn refilter(&mut self, cx: &mut Context<Self>) {
        let q = self.input.read(cx).text().trim().to_string();
        self.selected = 0;
        self.items = match self.mode {
            PaletteMode::Line => self.line_items(&q),
            PaletteMode::Files => self.file_items(&q, 300),
            PaletteMode::Actions => self.action_items(&q, cx),
            PaletteMode::Symbols => self.symbol_items(&q, 300),
            PaletteMode::Branches => self.branch_items(&q),
            PaletteMode::Everywhere => {
                let mut v = Vec::new();
                if !q.is_empty() {
                    v.extend(self.symbol_items(&q, 8).into_iter().filter(|i| matches!(i.badge, Some((_, Kind::Class)))).take(6));
                }
                v.extend(self.file_items(&q, 12));
                if !q.is_empty() {
                    v.extend(self.action_items(&q, cx).into_iter().take(5));
                }
                v
            }
        };
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
    }

    fn line_items(&self, q: &str) -> Vec<Item> {
        let mut parts = q.split([':', ',']);
        let row = parts.next().and_then(|s| s.trim().parse::<usize>().ok());
        let col = parts.next().and_then(|s| s.trim().parse::<usize>().ok()).unwrap_or(1);
        match row {
            Some(r) if r >= 1 => {
                let r = r.min(self.line_count.max(1));
                vec![Item {
                    label: format!("Go to line {r}, column {col}"),
                    detail: String::new(),
                    badge: None,
                    keys: Some("↵".into()),
                    hits: Vec::new(),
                    choice: Choice::Line(r - 1, col.saturating_sub(1)),
                }]
            }
            _ => vec![Item {
                label: format!("Type a line number between 1 and {}", self.line_count.max(1)),
                detail: String::new(),
                badge: None,
                keys: None,
                hits: Vec::new(),
                choice: Choice::Line(0, 0),
            }],
        }
    }

    fn file_items(&self, q: &str, limit: usize) -> Vec<Item> {
        let mk = |rel: &str, hits: Vec<u32>| {
            let (dir, name) = match rel.rfind('/') {
                Some(i) => (&rel[..i], &rel[i + 1..]),
                None => ("", rel),
            };
            let off = rel.len() - name.len();
            let name_hits = hits.iter().filter(|h| **h as usize >= rel[..off].chars().count()).map(|h| *h - rel[..off].chars().count() as u32).collect();
            Item {
                label: name.to_string(),
                detail: dir.to_string(),
                badge: Some(("", Kind::File)),
                keys: None,
                hits: name_hits,
                choice: Choice::File(self.root.join(rel)),
            }
        };
        if q.is_empty() {
            let mut out: Vec<Item> = self.recent.iter().map(|f| mk(f, Vec::new())).collect();
            out.extend(self.files.iter().filter(|f| !self.recent.contains(f)).take(limit.min(60)).map(|f| mk(f, Vec::new())));
            return out;
        }
        let pat = Pattern::parse(q, CaseMatching::Smart, Normalization::Smart);
        let mut m = Matcher::new(Config::DEFAULT.match_paths());
        let (mut buf, mut idx) = (Vec::new(), Vec::new());
        let mut scored: Vec<(u32, &String, Vec<u32>)> = Vec::new();
        for f in self.files.iter() {
            if let Some(s) = score(&pat, &mut m, f, &mut buf, &mut idx) {
                let name_len = f.rsplit('/').next().map(|n| n.len()).unwrap_or(f.len());
                let bonus = if idx.iter().all(|i| *i as usize >= f.chars().count() - name_len) { 40 } else { 0 };
                scored.push((s + bonus, f, idx.clone()));
            }
        }
        scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.len().cmp(&b.1.len())));
        scored.into_iter().take(limit).map(|(_, f, h)| mk(f, h)).collect()
    }

    fn action_items(&self, q: &str, cx: &App) -> Vec<Item> {
        let pat = Pattern::parse(q, CaseMatching::Ignore, Normalization::Smart);
        let mut m = Matcher::new(Config::DEFAULT);
        let (mut buf, mut idx) = (Vec::new(), Vec::new());
        let mut out: Vec<(u32, Item)> = Vec::new();
        for (i, a) in self.actions.iter().enumerate() {
            let s = if q.is_empty() { Some(0) } else { score(&pat, &mut m, a.label, &mut buf, &mut idx) };
            if let Some(s) = s {
                out.push((
                    s,
                    Item {
                        label: a.label.to_string(),
                        detail: String::new(),
                        badge: Some(("", Kind::Action)),
                        keys: Some(crate::keymap::label_for(a.action.name(), a.keys, cx)).filter(|k| !k.is_empty()).map(SharedString::from),
                        hits: if q.is_empty() { Vec::new() } else { idx.clone() },
                        choice: Choice::Action(i),
                    },
                ));
            }
        }
        if !q.is_empty() {
            out.sort_by_key(|o| std::cmp::Reverse(o.0));
        }
        out.into_iter().map(|(_, i)| i).collect()
    }

    fn symbol_items(&self, q: &str, limit: usize) -> Vec<Item> {
        if q.is_empty() {
            return Vec::new();
        }
        let Ok(idx) = self.index.read() else { return Vec::new() };
        let pat = Pattern::parse(q, CaseMatching::Smart, Normalization::Smart);
        let mut m = Matcher::new(Config::DEFAULT);
        let (mut buf, mut hits) = (Vec::new(), Vec::new());
        let mut scored: Vec<(u32, Item)> = Vec::new();
        for s in idx.all_symbols() {
            let kind = match s.kind {
                SymbolKind::Class | SymbolKind::Interface | SymbolKind::Trait | SymbolKind::Enum => Kind::Class,
                SymbolKind::Method => Kind::Method,
                SymbolKind::Function => Kind::Function,
                SymbolKind::Constant | SymbolKind::EnumCase => Kind::Const,
                SymbolKind::Property => Kind::Prop,
            };
            if s.vendor && !matches!(kind, Kind::Class) {
                continue;
            }
            let Some(sc) = score(&pat, &mut m, &s.name, &mut buf, &mut hits) else { continue };
            let mut sc = sc;
            if !s.vendor {
                sc += 30;
            }
            if matches!(kind, Kind::Class) {
                sc += 10;
            }
            let label = match &s.container {
                Some(c) if !matches!(kind, Kind::Class) => format!("{}::{}", c.rsplit('\\').next().unwrap_or(c), s.name),
                _ => s.name.clone(),
            };
            let shift = label.chars().count() as u32 - s.name.chars().count() as u32;
            let rel = s.path.strip_prefix(&self.root).map(|p| p.to_string_lossy().to_string()).unwrap_or_else(|_| s.path.to_string_lossy().to_string());
            let detail = if matches!(kind, Kind::Class) { s.fqn.clone() } else { format!("{rel}:{}", s.line + 1) };
            scored.push((
                sc,
                Item {
                    label,
                    detail,
                    badge: Some((s.kind.letter(), kind)),
                    keys: None,
                    hits: hits.iter().map(|h| h + shift).collect(),
                    choice: Choice::Symbol { path: s.path.as_ref().clone(), range: s.range.clone() },
                },
            ));
        }
        scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.label.len().cmp(&b.1.label.len())));
        scored.into_iter().take(limit).map(|(_, i)| i).collect()
    }

    fn branch_items(&self, q: &str) -> Vec<Item> {
        let pat = Pattern::parse(q, CaseMatching::Ignore, Normalization::Smart);
        let mut m = Matcher::new(Config::DEFAULT);
        let (mut buf, mut idx) = (Vec::new(), Vec::new());
        let mut out = Vec::new();
        for b in &self.branches {
            let s = if q.is_empty() { Some(0) } else { score(&pat, &mut m, b, &mut buf, &mut idx) };
            if s.is_some() {
                let current = self.current_branch.as_deref() == Some(b.as_str());
                out.push(Item {
                    label: b.clone(),
                    detail: if current { "current".into() } else { String::new() },
                    badge: Some(("", Kind::Branch)),
                    keys: None,
                    hits: if q.is_empty() { Vec::new() } else { idx.clone() },
                    choice: Choice::Branch(b.clone()),
                });
            }
        }
        if !q.is_empty() && !self.branches.iter().any(|b| b == q) && !q.contains(' ') {
            out.push(Item {
                label: format!("Create branch “{q}”"),
                detail: String::new(),
                badge: Some(("", Kind::Branch)),
                keys: None,
                hits: Vec::new(),
                choice: Choice::Branch(format!("+{q}")),
            });
        }
        out
    }

    fn title(&self) -> &'static str {
        match self.mode {
            PaletteMode::Everywhere => "Search everywhere",
            PaletteMode::Files => "Files",
            PaletteMode::Actions => "Actions",
            PaletteMode::Symbols => "Symbols",
            PaletteMode::Line => "Go to line",
            PaletteMode::Branches => "Branches",
        }
    }
}

impl Render for Palette {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.theme().clone();
        let items = self.items.clone();
        let selected = self.selected;
        let count = items.len();
        let hl = if t.dark { t.ac2 } else { t.ac };
        let list = uniform_list(
            "palette-items",
            count,
            cx.processor(move |_this, range: std::ops::Range<usize>, _window, cx| {
                let t = cx.theme().clone();
                range
                    .map(|i| {
                        let it = &items[i];
                        let on = i == selected;
                        let mut label = div().flex().flex_none();
                        let mut run = String::new();
                        let mut run_hit = false;
                        let flush = |label: gpui::Div, run: &mut String, hit: bool| {
                            if run.is_empty() {
                                return label;
                            }
                            let s = std::mem::take(run);
                            label.child(div().when(hit, |d| d.text_color(hl).font_weight(FontWeight::SEMIBOLD)).child(s))
                        };
                        for (ci, ch) in it.label.chars().enumerate() {
                            let h = it.hits.contains(&(ci as u32));
                            if h != run_hit {
                                label = flush(label, &mut run, run_hit);
                                run_hit = h;
                            }
                            run.push(ch);
                        }
                        label = flush(label, &mut run, run_hit);
                        let badge = match it.badge {
                            Some((_, Kind::File)) => icon_sized("files", 15., t.file_color(&it.label, false)).into_any_element(),
                            Some((_, Kind::Action)) => icon_sized("command", 15., t.tx3).into_any_element(),
                            Some((_, Kind::Branch)) => icon_sized("branch", 15., t.tx3).into_any_element(),
                            Some((l, k)) => {
                                let c = match k {
                                    Kind::Class => t.ty,
                                    Kind::Method | Kind::Function => t.fn_,
                                    Kind::Const => t.nu,
                                    Kind::Prop => t.va,
                                    _ => t.tx3,
                                };
                                sym_badge(l, c).into_any_element()
                            }
                            None => div().size(px(15.)).flex_none().into_any_element(),
                        };
                        div()
                            .id(i)
                            .w_full()
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .h(px(30.))
                            .w_full()
                            .px(px(12.))
                            .rounded(px(6.))
                            .text_size(px(13.))
                            .text_color(t.tx)
                            .when(on, |d| d.bg(t.acw))
                            .hover(|s| s.bg(t.bg4))
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.confirm(i, cx)))
                            .child(badge)
                            .child(label)
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_size(px(12.))
                                    .text_color(t.tx3)
                                    .child(it.detail.clone()),
                            )
                            .when_some(it.keys.clone(), |d, k| d.child(kbd(k, cx)))
                            .into_any_element()
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(&self.scroll)
        .px(px(6.))
        .h(px((count.min(12) as f32 * 30.).max(30.)));
        let empty = count == 0;
        let hint_mode = self.mode;
        div()
            .w(px(640.))
            .max_w(gpui::relative(0.9))
            .bg(t.bg3)
            .rounded(px(10.))
            .shadow(t.shadow())
            .overflow_hidden()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .h(px(46.))
                    .px(px(14.))
                    .border_b_1()
                    .border_color(t.line)
                    .child(icon_sized("search", 16., t.tx3))
                    .child(div().flex_1().child(self.input.clone()))
                    .child(div().text_size(px(11.5)).text_color(t.tx3).child(self.title())),
            )
            .child(
                div()
                    .py(px(6.))
                    .when(!empty, |d| d.child(list))
                    .when(empty, |d| d.child(div().h(px(36.)).px(px(18.)).flex().items_center().text_size(px(12.5)).text_color(t.tx3).child("No matches"))),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(14.))
                    .h(px(30.))
                    .px(px(14.))
                    .border_t_1()
                    .border_color(t.line)
                    .bg(t.bg2)
                    .text_size(px(11.5))
                    .text_color(t.tx3)
                    .child(div().flex().items_center().gap(px(4.)).child(kbd("↑↓", cx)).child("navigate"))
                    .child(div().flex().items_center().gap(px(4.)).child(kbd("↵", cx)).child("open"))
                    .child(div().flex().items_center().gap(px(4.)).child(kbd("esc", cx)).child("close"))
                    .child(div().flex_1())
                    .child(div().font_family(MONO_FONT).child(SharedString::from(match hint_mode {
                        PaletteMode::Everywhere => "⇧⇧",
                        PaletteMode::Files => "⌘P",
                        PaletteMode::Actions => "⌘⇧A",
                        PaletteMode::Symbols => "⌘⌥O",
                        PaletteMode::Line => "⌘L",
                        PaletteMode::Branches => "branch",
                    }))),
            )
    }
}
