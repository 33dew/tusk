use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use std::time::Instant;

use gpui::{
    AnyElement, App, AppContext, ClickEvent, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight, InteractiveElement, IntoElement,
    ParentElement, Render, ScrollHandle, StatefulInteractiveElement, Styled, Task, Window, div, prelude::FluentBuilder, px,
};
use tusk_php::Index;

use crate::actions::RunTinker;
use crate::editor::Editor;
use crate::laravel::ToolEvent;
use crate::runtime::{self, Runtime};
use crate::theme::{ActiveTheme, MONO_FONT};
use crate::ui::{ButtonKind, Tone, button, chip, icon_sized, spacer};

pub const RUNNER: &str = include_str!("../../../assets/php/tinker_runner.php");

#[derive(Clone, Debug, PartialEq)]
pub enum Item {
    Output(String),
    Result { line: Option<usize>, ms: String, text: String },
    Error(String),
}

pub struct Run {
    pub n: usize,
    pub runtime: String,
    pub ms: u128,
    pub items: Vec<Item>,
}

pub fn parse_output(stdout: &str, stderr: &str, ok: bool) -> Vec<Item> {
    let mut items = Vec::new();
    let mut line = None;
    let mut segs = stdout.split('\x1e');
    let lead = segs.next().unwrap_or("");
    let mut saw_marker = false;
    for seg in segs {
        saw_marker = true;
        let (head, rest) = seg.split_once('\n').unwrap_or((seg, ""));
        if let Some(n) = head.strip_prefix("LINE ") {
            line = n.trim().parse::<usize>().ok();
            push_output(&mut items, rest);
        } else if let Some(ms) = head.strip_prefix("RES ") {
            items.push(Item::Result { line, ms: ms.trim().to_string(), text: rest.trim_end_matches('\n').to_string() });
        } else if head == "END" {
            push_output(&mut items, rest);
        } else if let Some(msg) = head.strip_prefix("ERR ") {
            items.push(Item::Error(msg.trim().to_string()));
            push_output(&mut items, rest);
        }
    }
    if !saw_marker {
        let msg = [lead.trim(), stderr.trim()].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join("\n");
        if !msg.is_empty() || !ok {
            items.push(Item::Error(if msg.is_empty() { "PHP exited without output".into() } else { msg }));
        }
    } else if !ok && !stderr.trim().is_empty() {
        items.push(Item::Error(stderr.trim().to_string()));
    }
    items
}

fn push_output(items: &mut Vec<Item>, s: &str) {
    let t = s.trim_matches('\n');
    if !t.trim().is_empty() {
        items.push(Item::Output(t.to_string()));
    }
}

fn scratch_path(root: &Path) -> PathBuf {
    let name: String = root.to_string_lossy().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect();
    dirs::config_dir().unwrap_or_else(std::env::temp_dir).join("tusk").join("tinker").join(format!("{}.php", name.trim_matches('_')))
}

pub fn execute(root: &Path, rt: &Runtime, code: &str) -> Vec<Item> {
    match rt.run_script(root, "tinker", RUNNER, code.as_bytes()) {
        Ok(o) => parse_output(&o.stdout, &o.stderr, o.ok),
        Err(e) => vec![Item::Error(e.to_string())],
    }
}

pub struct TinkerView {
    focus: FocusHandle,
    root: PathBuf,
    editor: Entity<Editor>,
    runs: Vec<Run>,
    running: Option<Task<()>>,
    runtime: Runtime,
    docker: Option<Runtime>,
    scroll: ScrollHandle,
}

impl EventEmitter<ToolEvent> for TinkerView {}

impl Focusable for TinkerView {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.editor.read(cx).focus.clone()
    }
}

impl TinkerView {
    pub fn new(root: PathBuf, index: Arc<RwLock<Index>>, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        let path = scratch_path(&root);
        let content = std::fs::read_to_string(&path).unwrap_or_else(|_| "<?php\n\n".to_string());
        let editor = cx.new(|cx| {
            let mut e = Editor::open_file(path, &content, index, cx);
            e.lenient = true;
            e.set_text(&content, cx);
            e.go_to_line(content.lines().count(), 0, cx);
            e
        });
        let (runtime, docker) = runtime::choose(&root, cx);
        Self { focus: cx.focus_handle(), root, editor, runs: Vec::new(), running: None, runtime, docker, scroll: ScrollHandle::new() }
    }

    fn toggle_runtime(&mut self, cx: &mut Context<Self>) {
        self.runtime = runtime::toggle(&self.root, &self.runtime, &self.docker, cx);
        cx.notify();
    }

    pub fn run(&mut self, cx: &mut Context<Self>) {
        if self.running.is_some() {
            return;
        }
        if let Some(p) = self.editor.read(cx).path.clone()
            && let Some(dir) = p.parent()
        {
            let _ = std::fs::create_dir_all(dir);
            let _ = self.editor.update(cx, |e, cx| e.save(cx));
        }
        let code = self.editor.read(cx).text().to_string();
        let (root, rt) = (self.root.clone(), self.runtime.clone());
        let n = self.runs.last().map(|r| r.n + 1).unwrap_or(1);
        let label = rt.label();
        self.running = Some(cx.spawn(async move |this, cx| {
            let started = Instant::now();
            let items = cx.background_executor().spawn(async move { execute(&root, &rt, &code) }).await;
            let ms = started.elapsed().as_millis();
            let _ = this.update(cx, |v, cx| {
                v.running = None;
                v.runs.push(Run { n, runtime: label, ms, items });
                if v.runs.len() > 50 {
                    v.runs.remove(0);
                }
                v.scroll.scroll_to_bottom();
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn item_el(&self, item: &Item, cx: &App) -> AnyElement {
        let t = cx.theme().clone();
        let mono = |s: &str| div().font_family(MONO_FONT).text_size(px(12.5)).whitespace_normal().child(s.to_string());
        match item {
            Item::Result { line, ms, text } => div()
                .flex()
                .gap(px(10.))
                .px(px(14.))
                .py(px(4.))
                .child(div().w(px(34.)).flex_none().text_size(px(11.)).text_color(t.tx3).font_family(MONO_FONT).pt(px(2.)).child(line.map(|l| format!("L{}", l + 1)).unwrap_or_default()))
                .child(div().flex_none().text_color(t.ac).font_family(MONO_FONT).text_size(px(12.5)).child("⇒"))
                .child(mono(text).flex_1().min_w_0().text_color(t.tx))
                .child(div().flex_none().text_size(px(11.)).text_color(t.tx3).child(format!("{ms} ms")))
                .into_any_element(),
            Item::Output(s) => div().flex().gap(px(10.)).px(px(14.)).py(px(3.)).child(div().w(px(34.)).flex_none()).child(mono(s).flex_1().text_color(t.tx2)).into_any_element(),
            Item::Error(s) => div()
                .flex()
                .gap(px(10.))
                .mx(px(10.))
                .my(px(4.))
                .px(px(10.))
                .py(px(6.))
                .rounded(px(6.))
                .bg(t.err.opacity(0.1))
                .child(icon_sized("err", 14., t.err))
                .child(mono(s).flex_1().min_w_0().text_color(t.err))
                .into_any_element(),
        }
    }
}

impl Render for TinkerView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.theme().clone();
        let running = self.running.is_some();
        let header = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.))
            .h(px(44.))
            .px(px(14.))
            .border_b_1()
            .border_color(t.line)
            .child(icon_sized("terminal", 16., t.ac))
            .child(div().text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).child("Tinker"))
            .child(
                div()
                    .id("tinker-runtime")
                    .when(self.docker.is_some(), |d| d.cursor_pointer().on_click(cx.listener(|v, _: &ClickEvent, _, cx| v.toggle_runtime(cx))))
                    .child(chip(self.runtime.label(), if self.runtime == Runtime::Local { Tone::Neutral } else { Tone::Info }, cx)),
            )
            .when(self.docker.is_some(), |d| d.child(div().text_size(px(11.5)).text_color(t.tx3).child("click to switch")))
            .child(spacer())
            .when(!self.runs.is_empty(), |d| {
                d.child(button("tinker-clear", "Clear", ButtonKind::Ghost, true, cx).on_click(cx.listener(|v, _: &ClickEvent, _, cx| {
                    v.runs.clear();
                    cx.notify();
                })))
            })
            .child(
                button("tinker-run", if running { "Running…" } else { "Run  ⌘⏎" }, ButtonKind::Primary, true, cx)
                    .on_click(cx.listener(|v, _: &ClickEvent, _, cx| v.run(cx))),
            );
        let mut out = div().id("tinker-out").flex().flex_col().flex_1().min_h_0().overflow_y_scroll().track_scroll(&self.scroll).py(px(6.));
        if self.runs.is_empty() && !running {
            out = out.child(
                div()
                    .px(px(14.))
                    .py(px(10.))
                    .text_size(px(12.5))
                    .text_color(t.tx3)
                    .child("Write PHP above and press ⌘⏎. Every statement's result is shown separately; the app is fully booted, so models, facades and helpers work."),
            );
        }
        for r in &self.runs {
            out = out.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .px(px(14.))
                    .pt(px(8.))
                    .pb(px(4.))
                    .text_size(px(11.))
                    .text_color(t.tx3)
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(format!("#{}", r.n)))
                    .child(r.runtime.clone())
                    .child(format!("{} ms", r.ms))
                    .child(div().flex_1().h(px(1.)).bg(t.line)),
            );
            if r.items.is_empty() {
                out = out.child(div().px(px(58.)).py(px(3.)).text_size(px(12.)).text_color(t.tx3).child("No output"));
            }
            for it in &r.items {
                out = out.child(self.item_el(it, cx));
            }
        }
        if running {
            out = out.child(div().px(px(14.)).py(px(8.)).text_size(px(12.)).text_color(t.tx3).child("Running…"));
        }
        div()
            .id("tinker")
            .key_context("Tinker")
            .track_focus(&self.focus)
            .on_action(cx.listener(|v, _: &RunTinker, _, cx| v.run(cx)))
            .flex()
            .flex_col()
            .size_full()
            .bg(t.bg)
            .child(header)
            .child(div().h(px(220.)).flex_none().border_b_1().border_color(t.line).child(self.editor.clone()))
            .child(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_runner_output() {
        let out = "\x1eLINE 0\n\n\x1eRES 0.1\n2\n\x1eEND\n\x1eLINE 1\nhi\x1eLINE 2\n\n\x1eERR Exception: boom\n";
        let items = parse_output(out, "", true);
        assert_eq!(
            items,
            vec![
                Item::Result { line: Some(0), ms: "0.1".into(), text: "2".into() },
                Item::Output("hi".into()),
                Item::Error("Exception: boom".into()),
            ]
        );
        assert_eq!(parse_output("", "Fatal", false), vec![Item::Error("Fatal".into())]);
    }

}
