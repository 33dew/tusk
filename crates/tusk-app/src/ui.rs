use gpui::{
    AnyElement, App, Div, ElementId, FontWeight, Hsla, InteractiveElement, IntoElement, ParentElement, SharedString, Stateful,
    Styled, Svg, div, prelude::FluentBuilder, px, svg,
};

use crate::theme::{ActiveTheme, Theme};

pub fn icon(name: &str) -> Svg {
    svg().path(SharedString::from(format!("icons/{name}.svg"))).size(px(16.)).flex_none()
}

pub fn icon_sized(name: &str, size: f32, color: Hsla) -> Svg {
    icon(name).size(px(size)).text_color(color)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Neutral,
    Ok,
    Warn,
    Err,
    Info,
    Accent,
}

pub fn tone_colors(t: &Theme, tone: Tone) -> (Hsla, Hsla) {
    match tone {
        Tone::Neutral => (t.bg4, t.tx2),
        Tone::Ok => (t.okw, t.ok),
        Tone::Warn => (t.warnw, t.warn),
        Tone::Err => (t.errw, t.err),
        Tone::Info => (t.infow, t.info),
        Tone::Accent => (t.acw, if t.dark { t.ac2 } else { t.ac }),
    }
}

pub fn chip(text: impl Into<SharedString>, tone: Tone, cx: &App) -> Div {
    let (bg, fg) = tone_colors(cx.theme(), tone);
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(4.))
        .h(px(20.))
        .px(px(7.))
        .rounded(px(5.))
        .text_size(px(11.5))
        .font_weight(FontWeight::MEDIUM)
        .bg(bg)
        .text_color(fg)
        .whitespace_nowrap()
        .child(text.into())
}

pub fn kbd(text: impl Into<SharedString>, cx: &App) -> Div {
    let t = cx.theme();
    div()
        .flex_none()
        .px(px(5.))
        .rounded(px(4.))
        .border_1()
        .border_color(t.line2)
        .bg(t.bg2)
        .text_size(px(11.))
        .line_height(px(16.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(t.tx2)
        .whitespace_nowrap()
        .child(text.into())
}

pub fn sym_badge(letter: &str, color: Hsla) -> Div {
    div()
        .flex_none()
        .size(px(16.))
        .rounded(px(4.))
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(9.5))
        .font_weight(FontWeight::BOLD)
        .text_color(color)
        .bg(color.opacity(0.16))
        .child(letter.to_string())
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ButtonKind {
    Default,
    Primary,
    Ghost,
}

pub fn button(id: impl Into<ElementId>, label: impl Into<SharedString>, kind: ButtonKind, small: bool, cx: &App) -> Stateful<Div> {
    let t = cx.theme();
    let (bg, border, fg, hover_bg) = match kind {
        ButtonKind::Default => (t.bg3, t.line2, t.tx, t.bg4),
        ButtonKind::Primary => (t.ac, t.ac, t.ac_tx, t.ac2),
        ButtonKind::Ghost => (gpui::transparent_black(), gpui::transparent_black(), t.tx2, t.bg4),
    };
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .gap(px(6.))
        .h(px(if small { 24. } else { 30. }))
        .px(px(if small { 8. } else { 12. }))
        .rounded(px(if small { 5. } else { 6. }))
        .border_1()
        .border_color(border)
        .bg(bg)
        .text_color(fg)
        .text_size(px(if small { 12. } else { 13. }))
        .font_weight(FontWeight::MEDIUM)
        .whitespace_nowrap()
        .cursor_pointer()
        .hover(move |s| s.bg(hover_bg))
        .child(label.into())
}

pub fn icon_button(id: impl Into<ElementId>, name: &str, cx: &App) -> Stateful<Div> {
    let t = cx.theme();
    let hover_bg = t.bg4;
    let hover_tx = t.tx;
    div()
        .id(id)
        .flex_none()
        .size(px(24.))
        .rounded(px(5.))
        .flex()
        .items_center()
        .justify_center()
        .text_color(t.tx3)
        .cursor_pointer()
        .group("ib")
        .hover(move |s| s.bg(hover_bg).text_color(hover_tx))
        .child(icon_sized(name, 15., t.tx3).group_hover("ib", move |s| s.text_color(hover_tx)))
}

pub fn pill(id: impl Into<ElementId>, cx: &App) -> Stateful<Div> {
    let t = cx.theme();
    let hover_bg = t.bg4;
    let hover_tx = t.tx;
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .gap(px(6.))
        .h(px(26.))
        .px(px(8.))
        .rounded(px(6.))
        .text_color(t.tx2)
        .text_size(px(12.5))
        .font_weight(FontWeight::MEDIUM)
        .whitespace_nowrap()
        .cursor_pointer()
        .hover(move |s| s.bg(hover_bg).text_color(hover_tx))
}

pub fn checkbox(on: bool, cx: &App) -> Div {
    let t = cx.theme();
    div()
        .flex_none()
        .size(px(16.))
        .rounded(px(4.))
        .border(px(1.5))
        .flex()
        .items_center()
        .justify_center()
        .when(on, |d| d.bg(t.ac).border_color(t.ac).text_color(t.ac_tx).child(icon_sized("check", 12., t.ac_tx)))
        .when(!on, |d| d.border_color(t.line2).bg(t.bg))
}

pub fn spacer() -> Div {
    div().flex_1()
}

pub fn empty_state(icon_name: &str, title: impl Into<SharedString>, body: impl Into<SharedString>, cx: &App) -> AnyElement {
    let t = cx.theme();
    div()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(8.))
        .p(px(24.))
        .size_full()
        .text_center()
        .child(div().size(px(40.)).rounded(px(10.)).bg(t.bg4).flex().items_center().justify_center().child(icon_sized(icon_name, 20., t.tx3)))
        .child(div().text_size(px(14.)).font_weight(FontWeight::SEMIBOLD).text_color(t.tx).child(title.into()))
        .child(div().max_w(px(320.)).text_size(px(12.5)).text_color(t.tx3).child(body.into()))
        .into_any_element()
}

