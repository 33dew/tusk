use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::Duration;

use gpui::{
    AnyElement, AppContext, ClickEvent, Context, Entity, InteractiveElement, IntoElement, ParentElement, StatefulInteractiveElement, Styled, Task, Window, div,
    prelude::FluentBuilder, px,
};

use super::{Bottom, Workspace};
use crate::debugger::{self, Cmd, Event, Frame, Var};
use crate::editor::{Editor, EditorEvent};
use crate::runtime::{self, Runtime};
use crate::theme::{ActiveTheme, MONO_FONT};
use crate::ui::{ButtonKind, Tone, button, chip, icon_sized, spacer};

pub const PORT: u16 = 9003;

pub struct DebugState {
    handle: debugger::Handle,
    runtime: Runtime,
    pub port: Option<u16>,
    pub failed: Option<String>,
    pub connected: bool,
    pub running: bool,
    pub frames: Vec<Frame>,
    pub frame: usize,
    pub vars: Vec<Var>,
    pub expanded: HashSet<String>,
    pub loaded: HashMap<String, Vec<Var>>,
    pub evals: Vec<(String, Result<Var, String>)>,
    pub exception: Option<String>,
    pub eval_input: Entity<Editor>,
    _poll: Task<()>,
    _sub: gpui::Subscription,
}

impl Workspace {
    pub(super) fn toggle_breakpoint_at(&mut self, path: PathBuf, row: usize, cx: &mut Context<Self>) {
        let rows = self.breakpoints.entry(path.clone()).or_default();
        if let Some(i) = rows.iter().position(|r| *r == row) {
            rows.remove(i);
        } else {
            rows.push(row);
            rows.sort_unstable();
        }
        if rows.is_empty() {
            self.breakpoints.remove(&path);
        }
        self.push_breakpoints(cx);
    }

    pub(super) fn toggle_breakpoint_here(&mut self, cx: &mut Context<Self>) {
        let Some((path, row)) = self.active.and_then(|i| self.tabs.get(i)).map(|t| (t.path.clone(), t.editor.read(cx).cursor_point().row)) else { return };
        self.toggle_breakpoint_at(path, row, cx);
    }

    pub(super) fn push_breakpoints(&mut self, cx: &mut Context<Self>) {
        let eds: Vec<(PathBuf, Entity<Editor>)> = self.all_tabs().map(|t| (t.path.clone(), t.editor.clone())).collect();
        for (p, ed) in eds {
            let rows = self.breakpoints.get(&p).cloned().unwrap_or_default();
            ed.update(cx, |e, cx| {
                if e.breakpoints != rows {
                    e.breakpoints = rows;
                    cx.notify();
                }
            });
        }
        if let Some(d) = &self.debug {
            let _ = d.handle.cmds.send(Cmd::SetBreakpoints(self.breakpoints.clone()));
        }
        cx.notify();
    }

    pub(super) fn toggle_listening(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.debug.take().is_some() {
            self.clear_exec(cx);
            self.flash("Stopped listening for Xdebug", Tone::Neutral, cx);
            cx.notify();
            return;
        }
        let Some(root) = self.root.clone() else { return };
        let (rt, _) = runtime::choose(&root, cx);
        let handle = debugger::listen(PORT, root, rt.clone(), self.breakpoints.clone());
        let eval_input = cx.new(|cx| Editor::single_line("Evaluate expression, e.g. $user->email", cx));
        let sub = cx.subscribe_in(&eval_input, window, |w, ed, ev: &EditorEvent, _, cx| {
            if matches!(ev, EditorEvent::Submit) {
                let expr = ed.read(cx).text().trim().to_string();
                if !expr.is_empty() {
                    w.debug_cmd(Cmd::Eval(expr), cx);
                    ed.update(cx, |e, cx| e.set_text("", cx));
                }
            }
        });
        let poll = cx.spawn_in(window, async move |w, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(40)).await;
                let alive = w
                    .update_in(cx, |w, window, cx| {
                        let Some(d) = w.debug.as_ref() else { return false };
                        let mut evs = Vec::new();
                        while let Ok(ev) = d.handle.events.try_recv() {
                            evs.push(ev);
                        }
                        for ev in evs {
                            w.on_debug_event(ev, window, cx);
                        }
                        true
                    })
                    .unwrap_or(false);
                if !alive {
                    break;
                }
            }
        });
        self.debug = Some(DebugState {
            handle,
            runtime: rt,
            port: None,
            failed: None,
            connected: false,
            running: false,
            frames: Vec::new(),
            frame: 0,
            vars: Vec::new(),
            expanded: HashSet::new(),
            loaded: HashMap::new(),
            evals: Vec::new(),
            exception: None,
            eval_input,
            _poll: poll,
            _sub: sub,
        });
        self.set_bottom(Some(Bottom::Debug));
        cx.notify();
    }

    pub(super) fn debug_cmd(&mut self, cmd: Cmd, cx: &mut Context<Self>) {
        let Some(d) = self.debug.as_mut() else {
            self.flash("Start listening for Xdebug first (bug icon)", Tone::Warn, cx);
            return;
        };
        if !d.connected {
            return;
        }
        if matches!(cmd, Cmd::Run | Cmd::StepOver | Cmd::StepInto | Cmd::StepOut) {
            if d.running {
                return;
            }
            d.running = true;
        }
        let _ = d.handle.cmds.send(cmd);
        cx.notify();
    }

    fn clear_exec(&mut self, cx: &mut Context<Self>) {
        let eds: Vec<Entity<Editor>> = self.all_tabs().map(|t| t.editor.clone()).collect();
        for ed in eds {
            ed.update(cx, |e, cx| {
                if e.exec_row.is_some() {
                    e.exec_row = None;
                    cx.notify();
                }
            });
        }
    }

    fn show_frame(&mut self, f: &Frame, window: &mut Window, cx: &mut Context<Self>) {
        self.clear_exec(cx);
        if let Some(i) = self.open_file(f.file.clone(), true, window, cx) {
            let ed = self.tabs[i].editor.clone();
            let line = f.line;
            ed.update(cx, |e, cx| {
                e.exec_row = Some(line);
                e.go_to_line(line, 0, cx);
            });
        }
    }

    fn on_debug_event(&mut self, ev: Event, window: &mut Window, cx: &mut Context<Self>) {
        match ev {
            Event::Listening(p) => {
                if let Some(d) = self.debug.as_mut() {
                    d.port = Some(p);
                }
            }
            Event::ListenFailed(e) => {
                if let Some(d) = self.debug.as_mut() {
                    d.failed = Some(e.clone());
                }
                self.flash(format!("Could not listen: {e}"), Tone::Err, cx);
            }
            Event::Connected { file, .. } => {
                if let Some(d) = self.debug.as_mut() {
                    d.connected = true;
                    d.running = true;
                    d.frames.clear();
                    d.vars.clear();
                    d.evals.clear();
                    d.exception = None;
                }
                let name = file.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                self.flash(format!("Xdebug connected · {name}"), Tone::Info, cx);
            }
            Event::Running => {
                if let Some(d) = self.debug.as_mut() {
                    d.running = true;
                }
                self.clear_exec(cx);
            }
            Event::Break { frames, vars, exception } => {
                let first = frames.first().cloned();
                if let Some(d) = self.debug.as_mut() {
                    d.running = false;
                    d.frames = frames;
                    d.frame = 0;
                    d.vars = vars;
                    d.loaded.clear();
                    d.exception = exception;
                }
                if let Some(f) = first {
                    self.show_frame(&f, window, cx);
                }
                self.set_bottom(Some(Bottom::Debug));
                window.activate_window();
            }
            Event::FrameVars { level, vars } => {
                if let Some(d) = self.debug.as_mut()
                    && d.frame == level
                {
                    d.vars = vars;
                    d.loaded.clear();
                }
            }
            Event::Expanded { fullname, var } => {
                if let Some(d) = self.debug.as_mut() {
                    d.loaded.insert(fullname, var.children);
                }
            }
            Event::EvalResult { expr, result } => {
                if let Some(d) = self.debug.as_mut() {
                    d.evals.push((expr, result));
                }
            }
            Event::Ended => {
                if let Some(d) = self.debug.as_mut() {
                    d.connected = false;
                    d.running = false;
                    d.frames.clear();
                    d.vars.clear();
                }
                self.clear_exec(cx);
                self.flash("Debug session ended", Tone::Neutral, cx);
            }
        }
        cx.notify();
    }

    fn select_frame(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(f) = self.debug.as_ref().and_then(|d| d.frames.get(i).cloned()) else { return };
        if let Some(d) = self.debug.as_mut() {
            d.frame = i;
            let _ = d.handle.cmds.send(Cmd::SelectFrame(f.level));
        }
        self.show_frame(&f, window, cx);
        cx.notify();
    }

    fn toggle_var(&mut self, v: &Var, cx: &mut Context<Self>) {
        let Some(d) = self.debug.as_mut() else { return };
        if !d.expanded.remove(&v.fullname) {
            d.expanded.insert(v.fullname.clone());
            if v.children.is_empty() && !d.loaded.contains_key(&v.fullname) {
                let _ = d.handle.cmds.send(Cmd::Expand(v.fullname.clone()));
            }
        }
        cx.notify();
    }

    fn var_rows(&self, vars: &[Var], depth: usize, out: &mut Vec<AnyElement>, cx: &mut Context<Self>) {
        let t = cx.theme().clone();
        let Some(d) = self.debug.as_ref() else { return };
        for v in vars {
            let open = d.expanded.contains(&v.fullname);
            let expandable = v.num_children > 0;
            let vv = v.clone();
            let id = format!("var-{}-{}", depth, v.fullname);
            out.push(
                div()
                    .id(gpui::SharedString::from(id))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .h(px(22.))
                    .pl(px(10. + depth as f32 * 16.))
                    .pr(px(10.))
                    .text_size(px(12.))
                    .font_family(MONO_FONT)
                    .hover(|s| s.bg(t.bg3))
                    .when(expandable, |dd| dd.cursor_pointer().on_click(cx.listener(move |w, _: &ClickEvent, _, cx| w.toggle_var(&vv, cx))))
                    .child(div().w(px(10.)).text_color(t.tx3).child(if expandable { if open { "▾" } else { "▸" } } else { "" }))
                    .child(div().text_color(t.va).child(v.name.clone()))
                    .child(div().text_color(t.tx3).child("="))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_color(match v.kind.as_str() {
                                "string" => t.st,
                                "int" | "float" => t.nu,
                                "bool" | "null" => t.kw,
                                "object" => t.ty,
                                _ => t.tx2,
                            })
                            .child(v.value.clone()),
                    )
                    .child(div().text_size(px(10.5)).text_color(t.tx3).child(v.kind.clone()))
                    .into_any_element(),
            );
            if open {
                let children = if v.children.is_empty() { d.loaded.get(&v.fullname).cloned().unwrap_or_default() } else { v.children.clone() };
                if children.is_empty() && expandable {
                    out.push(div().pl(px(36. + depth as f32 * 16.)).h(px(20.)).text_size(px(11.5)).text_color(t.tx3).child("loading…").into_any_element());
                }
                self.var_rows(&children, depth + 1, out, cx);
            }
        }
    }

    pub(super) fn debug_content(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = cx.theme().clone();
        let Some(d) = self.debug.as_ref() else {
            return div()
                .flex()
                .flex_col()
                .gap(px(10.))
                .p(px(16.))
                .text_size(px(12.5))
                .text_color(t.tx2)
                .child("Debugging uses Xdebug 3. Click “Start listening”, then trigger a request or command with Xdebug enabled.")
                .child(button("dbg-listen", "Start listening on :9003", ButtonKind::Primary, true, cx).on_click(cx.listener(|w, _: &ClickEvent, window, cx| w.toggle_listening(window, cx))))
                .into_any_element();
        };
        let connected = d.connected;
        let paused = connected && !d.running;
        let tool = |id: &'static str, ic: &'static str, tip: &'static str, enabled: bool, cmd: Cmd, cx: &mut Context<Self>| {
            let t = cx.theme().clone();
            div()
                .id(id)
                .flex()
                .items_center()
                .gap(px(5.))
                .h(px(24.))
                .px(px(7.))
                .rounded(px(5.))
                .text_size(px(12.))
                .text_color(if enabled { t.tx } else { t.tx3.opacity(0.5) })
                .when(enabled, |dd| dd.cursor_pointer().hover(|s| s.bg(t.bg4)).on_click(cx.listener(move |w, _: &ClickEvent, _, cx| w.debug_cmd(cmd.clone(), cx))))
                .child(icon_sized(ic, 14., if enabled { t.ac } else { t.tx3.opacity(0.5) }))
                .child(tip)
        };
        let status = match (&d.failed, d.port, connected, d.running) {
            (Some(e), _, _, _) => chip(e.clone(), Tone::Err, cx),
            (_, None, _, _) => chip("Starting…", Tone::Neutral, cx),
            (_, Some(p), false, _) => chip(format!("Listening on :{p} · {}", d.runtime.label()), Tone::Info, cx),
            (_, _, true, true) => chip("Running", Tone::Ok, cx),
            (_, _, true, false) => chip("Paused", Tone::Warn, cx),
        };
        let toolbar = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(4.))
            .h(px(34.))
            .px(px(10.))
            .border_b_1()
            .border_color(t.line)
            .child(status)
            .child(div().w(px(8.)))
            .child(tool("dbg-resume", "play", "Resume F9", paused, Cmd::Run, cx))
            .child(tool("dbg-over", "stepover", "Over F8", paused, Cmd::StepOver, cx))
            .child(tool("dbg-into", "stepinto", "Into F7", paused, Cmd::StepInto, cx))
            .child(tool("dbg-out", "stepout", "Out ⇧F8", paused, Cmd::StepOut, cx))
            .child(tool("dbg-stop", "stop", "Stop", connected, Cmd::Stop, cx))
            .child(spacer())
            .child(button("dbg-unlisten", "Stop listening", ButtonKind::Ghost, true, cx).on_click(cx.listener(|w, _: &ClickEvent, window, cx| w.toggle_listening(window, cx))));
        if !connected {
            let docker = !matches!(d.runtime, Runtime::Local);
            let host = if docker { "host.docker.internal" } else { "127.0.0.1" };
            let lines = [
                "Waiting for Xdebug to connect. Make sure Xdebug 3 is installed and configured:".to_string(),
                "xdebug.mode=debug".to_string(),
                format!("xdebug.client_host={host}"),
                format!("xdebug.client_port={PORT}"),
                "xdebug.start_with_request=trigger   (then add ?XDEBUG_TRIGGER=1 or the browser extension)".to_string(),
                "CLI / tests: XDEBUG_TRIGGER=1 php artisan …".to_string(),
            ];
            let mut help = div().flex().flex_col().gap(px(4.)).p(px(16.)).text_size(px(12.5)).text_color(t.tx2);
            for (i, l) in lines.into_iter().enumerate() {
                help = help.child(if i == 0 { div().pb(px(4.)).child(l) } else { div().font_family(MONO_FONT).text_color(t.tx).pl(px(10.)).child(l) });
            }
            let bp_count: usize = self.breakpoints.values().map(|v| v.len()).sum();
            help = help.child(div().pt(px(8.)).text_color(t.tx3).child(format!("{bp_count} breakpoint(s) set · click a line number to toggle one")));
            return div().flex().flex_col().flex_1().min_h_0().child(toolbar).child(help).into_any_element();
        }
        let mut frames = div().id("dbg-frames").flex().flex_col().w(px(300.)).flex_none().border_r_1().border_color(t.line).overflow_y_scroll().py(px(4.));
        frames = frames.child(div().px(px(10.)).pb(px(4.)).text_size(px(11.)).text_color(t.tx3).child("FRAMES"));
        for (i, f) in d.frames.iter().enumerate() {
            let on = i == d.frame;
            let file = f.file.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
            frames = frames.child(
                div()
                    .id(("dbg-frame", i))
                    .flex()
                    .flex_col()
                    .px(px(10.))
                    .py(px(3.))
                    .cursor_pointer()
                    .when(on, |dd| dd.bg(t.bg4))
                    .hover(|s| s.bg(t.bg3))
                    .on_click(cx.listener(move |w, _: &ClickEvent, window, cx| w.select_frame(i, window, cx)))
                    .child(div().text_size(px(12.)).text_color(if on { t.tx } else { t.tx2 }).overflow_hidden().whitespace_nowrap().child(f.func.clone()))
                    .child(div().text_size(px(11.)).text_color(t.tx3).child(format!("{file}:{}", f.line + 1))),
            );
        }
        let mut var_els = Vec::new();
        self.var_rows(&d.vars, 0, &mut var_els, cx);
        let mut evals = div().flex().flex_col();
        for (expr, r) in d.evals.iter().rev().take(20).collect::<Vec<_>>().into_iter().rev() {
            let (txt, color) = match r {
                Ok(v) => (format!("{} = {}", expr, v.value), t.tx),
                Err(e) => (format!("{expr}: {e}"), t.err),
            };
            evals = evals.child(div().px(px(10.)).py(px(2.)).font_family(MONO_FONT).text_size(px(12.)).text_color(color).child(txt));
        }
        let vars_panel = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .when_some(d.exception.clone(), |dd, e| dd.child(div().mx(px(10.)).mt(px(6.)).px(px(10.)).py(px(5.)).rounded(px(6.)).bg(t.err.opacity(0.1)).text_color(t.err).text_size(px(12.)).child(e)))
            .child(div().id("dbg-vars").flex().flex_col().flex_1().min_h_0().overflow_y_scroll().py(px(4.)).children(var_els).child(evals))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(8.))
                    .h(px(32.))
                    .px(px(10.))
                    .border_t_1()
                    .border_color(t.line)
                    .child(div().text_color(t.ac).font_family(MONO_FONT).text_size(px(12.)).child("›"))
                    .child(div().flex_1().child(d.eval_input.clone())),
            );
        div().flex().flex_col().flex_1().min_h_0().child(toolbar).child(div().flex().flex_1().min_h_0().child(frames).child(vars_panel)).into_any_element()
    }

}
