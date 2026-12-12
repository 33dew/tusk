use gpui::{
    App, AppContext, Context, EventEmitter, FocusHandle, Focusable, FontWeight, Global, InteractiveElement, IntoElement, ParentElement, Render,
    SharedString, StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder, px,
};
use serde::{Deserialize, Serialize};

use crate::theme::{ActiveTheme, MONO_FONT};
use crate::ui::icon_sized;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub editor_font: String,
    pub font_size: f32,
    pub line_height: f32,
    pub tab_size: usize,
    pub use_tabs: bool,
    pub format_on_save: bool,
    pub keymap: std::collections::BTreeMap<String, String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self { editor_font: MONO_FONT.to_string(), font_size: 13., line_height: 1.55, tab_size: 4, use_tabs: false, format_on_save: false, keymap: Default::default() }
    }
}

impl Global for Settings {}

impl Settings {
    pub fn indent_unit(&self) -> String {
        if self.use_tabs { "\t".to_string() } else { " ".repeat(self.tab_size.max(1)) }
    }

    pub fn line_px(&self) -> f32 {
        (self.font_size * self.line_height).round()
    }
}

const MONO_CANDIDATES: &[&str] = &[
    "JetBrains Mono",
    "Fira Code",
    "SF Mono",
    "Menlo",
    "Monaco",
    "Source Code Pro",
    "Cascadia Code",
    "Hack",
    "IBM Plex Mono",
    "Iosevka",
    "Ubuntu Mono",
    "Courier New",
];

pub enum SettingsEvent {
    Changed(Settings),
    ToggleTheme,
    Close,
}

#[derive(Clone, Copy, PartialEq)]
enum Section {
    Editor,
    Code,
    Keymap,
    Appearance,
}

pub struct KeyRow {
    pub label: &'static str,
    pub name: String,
    pub default: String,
}

pub struct SettingsView {
    focus: FocusHandle,
    pub settings: Settings,
    fonts: Vec<String>,
    section: Section,
    key_rows: Vec<KeyRow>,
    key_filter: gpui::Entity<crate::editor::Editor>,
    recording: Option<String>,
    intercept: Option<gpui::Subscription>,
    _subs: Vec<gpui::Subscription>,
}

impl EventEmitter<SettingsEvent> for SettingsView {}

impl Focusable for SettingsView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl SettingsView {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let installed = cx.text_system().all_font_names();
        let mut fonts: Vec<String> = MONO_CANDIDATES.iter().filter(|f| installed.iter().any(|i| i == *f)).map(|s| s.to_string()).collect();
        if !fonts.iter().any(|f| f == MONO_FONT) {
            fonts.insert(0, MONO_FONT.to_string());
        }
        let settings = cx.try_global::<Settings>().cloned().unwrap_or_default();
        if !fonts.contains(&settings.editor_font) {
            fonts.push(settings.editor_font.clone());
        }
        let mut defaults: std::collections::HashMap<String, String> = std::collections::HashMap::new();
        for b in crate::actions::default_bindings() {
            let keys = b.keystrokes().iter().filter_map(|k| crate::keymap::keystroke_string(k.inner())).collect::<Vec<_>>().join(" ");
            defaults.entry(b.action().name().to_string()).or_insert(keys);
        }
        let mut key_rows: Vec<KeyRow> = crate::workspace::action_list()
            .into_iter()
            .map(|a| {
                let name = a.action.name().to_string();
                KeyRow { label: a.label, default: defaults.get(&name).cloned().unwrap_or_default(), name }
            })
            .collect();
        let extra: &[(&'static str, &str)] = &[
            ("Editor: Find", "editor::Find"),
            ("Editor: Replace", "editor::FindReplace"),
            ("Editor: Go to Definition", "editor::GoToDefinition"),
            ("Editor: Go to Implementation", "editor::GoToImplementation"),
            ("Editor: Optimize Imports", "editor::OptimizeImports"),
            ("Editor: Show Quick Fixes", "editor::ShowFixes"),
            ("Editor: Show Completions", "editor::ShowCompletions"),
            ("Editor: Toggle Comment", "editor::ToggleComment"),
            ("Editor: Duplicate Line", "editor::DuplicateLine"),
            ("Editor: Delete Line", "editor::DeleteLine"),
            ("Editor: Move Line Up", "editor::MoveLineUp"),
            ("Editor: Move Line Down", "editor::MoveLineDown"),
            ("Editor: Select Next Occurrence", "editor::SelectNextOccurrence"),
            ("Editor: Select All Occurrences", "editor::SelectAllOccurrences"),
            ("Editor: Add Caret Above", "editor::AddCaretAbove"),
            ("Editor: Add Caret Below", "editor::AddCaretBelow"),
            ("Editor: Fold", "editor::Fold"),
            ("Editor: Unfold", "editor::Unfold"),
            ("Editor: Fold All", "editor::FoldAll"),
            ("Editor: Unfold All", "editor::UnfoldAll"),
            ("Editor: Format Document", "editor::FormatDocument"),
        ];
        for (label, name) in extra {
            if defaults.contains_key(*name) && !key_rows.iter().any(|r| r.name == *name) {
                key_rows.push(KeyRow { label, name: name.to_string(), default: defaults[*name].clone() });
            }
        }
        let key_filter = cx.new(|cx| crate::editor::Editor::single_line("Search shortcuts", cx));
        let subs = vec![cx.subscribe(&key_filter, |_, _, ev: &crate::editor::EditorEvent, cx| {
            if matches!(ev, crate::editor::EditorEvent::Edited) {
                cx.notify()
            }
        })];
        Self { focus: cx.focus_handle(), settings, fonts, section: Section::Editor, key_rows, key_filter, recording: None, intercept: None, _subs: subs }
    }

    fn effective(&self, r: &KeyRow) -> String {
        self.settings.keymap.get(&r.name).cloned().unwrap_or_else(|| r.default.clone())
    }

    fn start_recording(&mut self, name: String, cx: &mut Context<Self>) {
        self.recording = Some(name);
        let weak = cx.entity().downgrade();
        self.intercept = Some(cx.intercept_keystrokes(move |ev, _, cx| {
            if ev.keystroke.key == "escape" && !ev.keystroke.modifiers.modified() {
                cx.stop_propagation();
                let _ = weak.update(cx, |v, cx| {
                    v.recording = None;
                    v.intercept = None;
                    cx.notify();
                });
                return;
            }
            let Some(keys) = crate::keymap::keystroke_string(&ev.keystroke) else { return };
            cx.stop_propagation();
            let _ = weak.update(cx, |v, cx| {
                if let Some(name) = v.recording.take() {
                    v.change(cx, |s| {
                        s.keymap.insert(name, keys);
                    });
                }
                v.intercept = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn keymap_section(&self, cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
        let t = cx.theme().clone();
        let q = self.key_filter.read(cx).text().to_ascii_lowercase();
        let mut counts: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
        for r in &self.key_rows {
            let k = self.effective(r);
            if !k.is_empty() {
                *counts.entry(k).or_default() += 1;
            }
        }
        let mut out: Vec<gpui::AnyElement> = vec![
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .pt(px(14.))
                .pb(px(8.))
                .child(div().flex_1().h(px(28.)).px(px(8.)).flex().items_center().rounded(px(6.)).bg(t.bg3).border_1().border_color(t.line2).child(self.key_filter.clone()))
                .when(!self.settings.keymap.is_empty(), |d| {
                    d.child(
                        div()
                            .id("keys-reset-all")
                            .text_size(px(12.))
                            .text_color(t.tx3)
                            .cursor_pointer()
                            .hover(|s| s.text_color(t.tx))
                            .child(format!("Reset all ({})", self.settings.keymap.len()))
                            .on_click(cx.listener(|v, _, _, cx| v.change(cx, |s| s.keymap.clear()))),
                    )
                })
                .into_any_element(),
        ];
        for (i, r) in self.key_rows.iter().enumerate() {
            let keys = self.effective(r);
            let disp = crate::keymap::display(&keys);
            if !q.is_empty() && !r.label.to_ascii_lowercase().contains(&q) && !disp.to_ascii_lowercase().contains(&q) {
                continue;
            }
            let custom = self.settings.keymap.contains_key(&r.name);
            let recording = self.recording.as_deref() == Some(r.name.as_str());
            let conflict = !keys.is_empty() && counts.get(&keys).copied().unwrap_or(0) > 1;
            let name = r.name.clone();
            let name2 = r.name.clone();
            let name3 = r.name.clone();
            out.push(
                div()
                    .id(("key-row", i))
                    .group("key-row")
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .h(px(32.))
                    .px(px(6.))
                    .rounded(px(5.))
                    .hover(|s| s.bg(t.bg3))
                    .child(div().flex_1().min_w_0().text_size(px(12.5)).text_color(t.tx).overflow_hidden().whitespace_nowrap().child(r.label))
                    .when(conflict, |d| d.child(div().text_size(px(11.)).text_color(t.warn).child("conflict")))
                    .when(custom && !recording, |d| {
                        d.child(
                            div()
                                .id(("key-reset", i))
                                .invisible()
                                .group_hover("key-row", |s| s.visible())
                                .text_size(px(11.5))
                                .text_color(t.tx3)
                                .cursor_pointer()
                                .hover(|s| s.text_color(t.tx))
                                .child("Reset")
                                .on_click(cx.listener(move |v, _, _, cx| {
                                    let n = name2.clone();
                                    v.change(cx, |s| {
                                        s.keymap.remove(&n);
                                    })
                                })),
                        )
                    })
                    .when(!keys.is_empty() && !recording, |d| {
                        d.child(
                            div()
                                .id(("key-clear", i))
                                .invisible()
                                .group_hover("key-row", |s| s.visible())
                                .text_size(px(11.5))
                                .text_color(t.tx3)
                                .cursor_pointer()
                                .hover(|s| s.text_color(t.tx))
                                .child("Remove")
                                .on_click(cx.listener(move |v, _, _, cx| {
                                    let n = name3.clone();
                                    v.change(cx, |s| {
                                        s.keymap.insert(n, String::new());
                                    })
                                })),
                        )
                    })
                    .child(
                        div()
                            .id(("key-rec", i))
                            .min_w(px(96.))
                            .h(px(24.))
                            .px(px(8.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(5.))
                            .border_1()
                            .border_color(if recording { t.ac } else if custom { t.ac.opacity(0.5) } else { t.line2 })
                            .bg(if recording { t.ac.opacity(0.12) } else { t.bg3 })
                            .cursor_pointer()
                            .font_family(MONO_FONT)
                            .text_size(px(12.))
                            .text_color(if recording { t.ac } else if keys.is_empty() { t.tx3 } else { t.tx })
                            .child(if recording { "Press keys…".to_string() } else if keys.is_empty() { "—".to_string() } else { disp })
                            .on_click(cx.listener(move |v, _, _, cx| v.start_recording(name.clone(), cx))),
                    )
                    .into_any_element(),
            );
        }
        out
    }

    fn change(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut Settings)) {
        f(&mut self.settings);
        self.settings.font_size = self.settings.font_size.clamp(9., 28.);
        self.settings.line_height = (self.settings.line_height * 100.).round().clamp(110., 220.) / 100.;
        self.settings.tab_size = self.settings.tab_size.clamp(1, 8);
        cx.emit(SettingsEvent::Changed(self.settings.clone()));
        cx.notify();
    }

    fn row(&self, label: &'static str, hint: &'static str, control: impl IntoElement + 'static, cx: &App) -> gpui::Div {
        let t = cx.theme();
        div()
            .flex()
            .items_center()
            .gap(px(16.))
            .py(px(10.))
            .border_b_1()
            .border_color(t.line)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(div().text_size(px(13.)).text_color(t.tx).child(label))
                    .child(div().text_size(px(11.5)).text_color(t.tx3).child(hint)),
            )
            .child(control)
    }

    fn stepper(&self, id: &'static str, value: String, cx: &mut Context<Self>, dec: fn(&mut Settings), inc: fn(&mut Settings)) -> impl IntoElement + use<> {
        let t = cx.theme().clone();
        let b = |id: SharedString, icon: &'static str, cx: &mut Context<Self>, f: fn(&mut Settings)| {
            div()
                .id(id)
                .size(px(26.))
                .flex()
                .items_center()
                .justify_center()
                .hover(|s| s.bg(t.bg4))
                .cursor_pointer()
                .child(icon_sized(icon, 13., t.tx2))
                .on_click(cx.listener(move |v, _, _, cx| v.change(cx, f)))
        };
        div()
            .flex()
            .items_center()
            .rounded(px(5.))
            .border_1()
            .border_color(t.line2)
            .bg(t.bg)
            .overflow_hidden()
            .child(b(format!("{id}-dec").into(), "minus", cx, dec))
            .child(
                div()
                    .w(px(54.))
                    .flex()
                    .justify_center()
                    .font_family(MONO_FONT)
                    .text_size(px(12.))
                    .text_color(t.tx)
                    .child(value),
            )
            .child(b(format!("{id}-inc").into(), "plus", cx, inc))
    }

    fn switch(&self, id: &'static str, on: bool, cx: &mut Context<Self>, f: fn(&mut Settings)) -> impl IntoElement + use<> {
        let t = cx.theme().clone();
        div()
            .id(id)
            .w(px(36.))
            .h(px(20.))
            .flex_none()
            .rounded_full()
            .p(px(2.))
            .flex()
            .when(on, |d| d.justify_end().bg(t.ac))
            .when(!on, |d| d.bg(t.bg4))
            .cursor_pointer()
            .child(div().size(px(16.)).rounded_full().bg(if on { t.ac_tx } else { t.tx2 }))
            .on_click(cx.listener(move |v, _, _, cx| v.change(cx, f)))
    }

    fn segmented<T: Clone + PartialEq + 'static>(
        &self,
        id: &'static str,
        options: Vec<(SharedString, T)>,
        current: T,
        cx: &mut Context<Self>,
        apply: fn(&mut Settings, T),
    ) -> impl IntoElement + use<T> {
        let t = cx.theme().clone();
        div().flex().rounded(px(5.)).border_1().border_color(t.line2).overflow_hidden().children(options.into_iter().enumerate().map(
            |(i, (label, val))| {
                let on = val == current;
                div()
                    .id(SharedString::from(format!("{id}-{i}")))
                    .px(px(10.))
                    .h(px(26.))
                    .flex()
                    .items_center()
                    .text_size(px(12.))
                    .when(i > 0, |d| d.border_l_1().border_color(t.line2))
                    .when(on, |d| d.bg(t.ac).text_color(t.ac_tx))
                    .when(!on, |d| d.bg(t.bg).text_color(t.tx2).hover(|s| s.bg(t.bg4)))
                    .cursor_pointer()
                    .child(label)
                    .on_click(cx.listener(move |v, _, _, cx| {
                        let val = val.clone();
                        v.change(cx, move |s| apply(s, val));
                    }))
            },
        ))
    }

    fn editor_section(&self, cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
        let t = cx.theme().clone();
        let s = self.settings.clone();
        let fonts = div().flex().flex_wrap().gap(px(6.)).max_w(px(330.)).justify_end().children(self.fonts.iter().enumerate().map(|(i, f)| {
            let on = *f == s.editor_font;
            let name = f.clone();
            div()
                .id(("font", i))
                .px(px(8.))
                .h(px(24.))
                .flex()
                .items_center()
                .rounded(px(4.))
                .border_1()
                .border_color(if on { t.ac } else { t.line2 })
                .when(on, |d| d.bg(t.acw))
                .font_family(SharedString::from(f.clone()))
                .text_size(px(12.))
                .text_color(if on { t.tx } else { t.tx2 })
                .cursor_pointer()
                .hover(|s| s.bg(t.bg4))
                .child(f.clone())
                .on_click(cx.listener(move |v, _, _, cx| {
                    let n = name.clone();
                    v.change(cx, move |s| s.editor_font = n);
                }))
        }));
        let preview = div()
            .mt(px(14.))
            .p(px(12.))
            .rounded(px(6.))
            .bg(t.bg)
            .border_1()
            .border_color(t.line)
            .font_family(SharedString::from(s.editor_font.clone()))
            .text_size(px(s.font_size))
            .line_height(px(s.line_px()))
            .children(
                [
                    ("public function ", t.kw, "total", t.fn_, "(): Money", t.ty),
                    (&*format!("{}return ", s.indent_unit().replace('\t', "    ")), t.kw, "$this", t.va, "->items->sum('price');", t.tx),
                ]
                .into_iter()
                .map(|(a, ca, b, cb, c, cc)| {
                    div()
                        .flex()
                        .whitespace_nowrap()
                        .child(div().text_color(ca).child(a.to_string()))
                        .child(div().text_color(cb).child(b.to_string()))
                        .child(div().text_color(cc).child(c.to_string()))
                }),
            );
        vec![
            self.row("Font", "Editor font family (installed monospace fonts)", fonts, cx).into_any_element(),
            self.row(
                "Font size",
                "Also changeable with ⌘⌥+ / ⌘⌥− / ⌘0",
                self.stepper("fs", format!("{:.0} px", s.font_size), cx, |s| s.font_size -= 1., |s| s.font_size += 1.),
                cx,
            )
            .into_any_element(),
            self.row(
                "Line height",
                "Multiple of the font size",
                self.stepper("lh", format!("{:.2}", s.line_height), cx, |s| s.line_height -= 0.05, |s| s.line_height += 0.05),
                cx,
            )
            .into_any_element(),
            preview.into_any_element(),
        ]
    }

    fn code_section(&self, cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
        let s = self.settings.clone();
        vec![
            self.row(
                "Indent with",
                "What Tab and auto-indent insert",
                self.segmented("indent", vec![("Spaces".into(), false), ("Tabs".into(), true)], s.use_tabs, cx, |s, v| s.use_tabs = v),
                cx,
            )
            .into_any_element(),
            self.row(
                "Tab size",
                "Indent width and how tab characters are drawn",
                self.segmented("tabsize", vec![("2".into(), 2usize), ("4".into(), 4), ("8".into(), 8)], s.tab_size, cx, |s, v| s.tab_size = v),
                cx,
            )
            .into_any_element(),
            self.row(
                "Format on save",
                "Run Laravel Pint on PHP files after saving (needs vendor/bin/pint)",
                self.switch("fos", s.format_on_save, cx, |s| s.format_on_save = !s.format_on_save),
                cx,
            )
            .into_any_element(),
        ]
    }

    fn appearance_section(&self, cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
        let t = cx.theme().clone();
        let dark = t.dark;
        let card = |id: &'static str, label: &'static str, is_dark: bool, cx: &mut Context<Self>| {
            let on = dark == is_dark;
            let (bg, fg, line) = if is_dark { (gpui::rgb(0x15161a), gpui::rgb(0x8b8fa3), gpui::rgb(0x2a2c33)) } else { (gpui::rgb(0xf7f7f9), gpui::rgb(0x6b6f80), gpui::rgb(0xdedfe5)) };
            div()
                .id(id)
                .w(px(150.))
                .flex()
                .flex_col()
                .gap(px(6.))
                .cursor_pointer()
                .child(
                    div()
                        .h(px(80.))
                        .rounded(px(6.))
                        .border_2()
                        .border_color(if on { t.ac } else { t.line2 })
                        .bg(bg)
                        .p(px(10.))
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .child(div().h(px(6.)).w(px(70.)).rounded(px(3.)).bg(fg))
                        .child(div().h(px(6.)).w(px(100.)).rounded(px(3.)).bg(line))
                        .child(div().h(px(6.)).w(px(50.)).rounded(px(3.)).bg(t.ac)),
                )
                .child(div().text_size(px(12.)).text_color(if on { t.tx } else { t.tx2 }).child(label))
                .on_click(cx.listener(move |_, _, _, cx| {
                    if !on {
                        cx.emit(SettingsEvent::ToggleTheme);
                    }
                }))
        };
        vec![
            div()
                .py(px(12.))
                .flex()
                .flex_col()
                .gap(px(10.))
                .child(div().text_size(px(13.)).text_color(t.tx).child("Theme"))
                .child(div().flex().gap(px(14.)).child(card("th-dark", "Dark", true, cx)).child(card("th-light", "Light", false, cx)))
                .into_any_element(),
        ]
    }
}

impl Render for SettingsView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.theme().clone();
        let nav = |id: &'static str, icon: &'static str, label: &'static str, sec: Section, cur: Section, cx: &mut Context<Self>| {
            let on = sec == cur;
            div()
                .id(id)
                .flex()
                .items_center()
                .gap(px(8.))
                .h(px(28.))
                .px(px(8.))
                .rounded(px(5.))
                .text_size(px(12.5))
                .text_color(if on { t.tx } else { t.tx2 })
                .when(on, |d| d.bg(t.bg4))
                .when(!on, |d| d.hover(|s| s.bg(t.bg3)))
                .cursor_pointer()
                .child(icon_sized(icon, 14., if on { t.ac } else { t.tx3 }))
                .child(label)
                .on_click(cx.listener(move |v, _, _, cx| {
                    v.section = sec;
                    cx.notify();
                }))
        };
        let cur = self.section;
        let (title, body) = match cur {
            Section::Editor => ("Editor", self.editor_section(cx)),
            Section::Code => ("Code style & tools", self.code_section(cx)),
            Section::Keymap => ("Keyboard shortcuts", self.keymap_section(cx)),
            Section::Appearance => ("Appearance", self.appearance_section(cx)),
        };
        div()
            .id("settings")
            .track_focus(&self.focus)
            .key_context("Settings")
            .on_key_down(cx.listener(|v, ev: &gpui::KeyDownEvent, _, cx| {
                if ev.keystroke.key == "escape" && v.recording.is_none() {
                    cx.emit(SettingsEvent::Close);
                }
            }))
            .w(px(760.))
            .h(px(520.))
            .flex()
            .bg(t.bg2)
            .border_1()
            .border_color(t.line2)
            .rounded(px(10.))
            .shadow_lg()
            .overflow_hidden()
            .child(
                div()
                    .w(px(190.))
                    .flex_none()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .p(px(10.))
                    .bg(t.bg)
                    .border_r_1()
                    .border_color(t.line)
                    .child(div().px(px(8.)).pb(px(10.)).pt(px(4.)).text_size(px(14.)).font_weight(FontWeight::SEMIBOLD).text_color(t.tx).child("Settings"))
                    .child(nav("nav-editor", "code", "Editor", Section::Editor, cur, cx))
                    .child(nav("nav-code", "sliders", "Code style & tools", Section::Code, cur, cx))
                    .child(nav("nav-keymap", "command", "Keyboard shortcuts", Section::Keymap, cur, cx))
                    .child(nav("nav-appearance", "sun", "Appearance", Section::Appearance, cur, cx))
                    .child(div().flex_1())
                    .child(div().px(px(8.)).text_size(px(11.)).text_color(t.tx3).child("Saved automatically")),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .h(px(48.))
                            .px(px(20.))
                            .border_b_1()
                            .border_color(t.line)
                            .child(div().flex_1().text_size(px(14.)).font_weight(FontWeight::SEMIBOLD).text_color(t.tx).child(title))
                            .child(
                                div()
                                    .id("settings-close")
                                    .size(px(26.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .rounded(px(5.))
                                    .hover(|s| s.bg(t.bg4))
                                    .cursor_pointer()
                                    .child(icon_sized("x", 14., t.tx2))
                                    .on_click(cx.listener(|_, _, _, cx| cx.emit(SettingsEvent::Close))),
                            ),
                    )
                    .child(div().id("settings-body").flex_1().min_h_0().overflow_y_scroll().px(px(20.)).pb(px(16.)).children(body)),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn indent_unit_and_line() {
        let mut s = Settings::default();
        assert_eq!(s.indent_unit(), "    ");
        s.tab_size = 2;
        assert_eq!(s.indent_unit(), "  ");
        s.use_tabs = true;
        assert_eq!(s.indent_unit(), "\t");
        assert_eq!(Settings::default().line_px(), 20.);
    }

    #[test]
    fn deserializes_partial() {
        let s: Settings = serde_json::from_str(r#"{"font_size": 15}"#).unwrap();
        assert_eq!(s.font_size, 15.);
        assert_eq!(s.tab_size, 4);
    }
}
