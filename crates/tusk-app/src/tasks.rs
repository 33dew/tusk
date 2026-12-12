use std::collections::HashSet;
use std::path::{Path, PathBuf};

use gpui::{
    AnyElement, App, AppContext, ClickEvent, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight, InteractiveElement, IntoElement,
    ParentElement, Render, StatefulInteractiveElement, Styled, Subscription, Window, div, prelude::FluentBuilder, px,
};
use regex::Regex;

use crate::editor::{Editor, EditorEvent};
use crate::laravel::{ToolEvent, shell_quote};
use crate::theme::{ActiveTheme, MONO_FONT};
use crate::ui::{ButtonKind, button, icon_button, icon_sized, spacer};

#[derive(Clone, Debug, PartialEq)]
pub enum Source {
    Make,
    Composer,
    Npm(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Task {
    pub name: String,
    pub desc: Option<String>,
    pub section: Option<String>,
    pub body: Vec<String>,
    pub line: usize,
}

#[derive(Clone, Debug)]
pub struct TaskGroup {
    pub source: Source,
    pub file: PathBuf,
    pub dir: PathBuf,
    pub label: String,
    pub tasks: Vec<Task>,
}

pub fn parse_makefile(src: &str) -> Vec<Task> {
    let target = Regex::new(r"^([A-Za-z0-9_][A-Za-z0-9_.\-/ ]*?)\s*::?(?:[^=]|$)(.*)$").unwrap();
    let mut tasks: Vec<Task> = Vec::new();
    let mut comment: Vec<String> = Vec::new();
    let mut section: Option<String> = None;
    let mut current: Option<usize> = None;
    let lines: Vec<&str> = src.lines().collect();
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        let ln = i;
        i += 1;
        if line.starts_with('\t') {
            if let Some(c) = current {
                let cmd = line.trim().to_string();
                if !cmd.is_empty() {
                    tasks[c].body.push(cmd);
                }
            }
            continue;
        }
        current = None;
        let trimmed = line.trim();
        if trimmed.is_empty() {
            comment.clear();
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix('#') {
            let hashes = trimmed.chars().take_while(|c| *c == '#').count();
            let text = rest.trim_start_matches('#').trim().to_string();
            if hashes >= 3 && !text.is_empty() {
                section = Some(text);
                comment.clear();
            } else if !text.is_empty() {
                comment.push(text);
            }
            continue;
        }
        if trimmed.starts_with('.') || trimmed.contains(":=") || trimmed.contains("?=") || trimmed.contains("+=") || trimmed.starts_with("include ") || trimmed.starts_with("-include ") || trimmed.starts_with("export ") || trimmed.starts_with("define ") || trimmed.starts_with("ifeq") || trimmed.starts_with("ifneq") || trimmed.starts_with("ifdef") || trimmed.starts_with("ifndef") || trimmed.starts_with("endif") || trimmed.starts_with("else") {
            comment.clear();
            continue;
        }
        let mut full = line.to_string();
        while full.ends_with('\\') && i < lines.len() {
            full.pop();
            full.push(' ');
            full.push_str(lines[i].trim());
            i += 1;
        }
        let Some(c) = target.captures(&full) else {
            comment.clear();
            continue;
        };
        let rest = c.get(2).map(|m| m.as_str()).unwrap_or("");
        if rest.trim_start().starts_with('=') {
            comment.clear();
            continue;
        }
        let inline = rest.split_once("##").map(|(_, d)| d.trim().to_string()).filter(|d| !d.is_empty());
        let desc = inline.or_else(|| (!comment.is_empty()).then(|| comment.join(" ")));
        comment.clear();
        let names: Vec<&str> = c[1].split_whitespace().filter(|n| !n.contains('%')).collect();
        for n in names {
            if let Some(existing) = tasks.iter().position(|t| t.name == n) {
                current = Some(existing);
                if tasks[existing].desc.is_none() {
                    tasks[existing].desc = desc.clone();
                }
                continue;
            }
            tasks.push(Task { name: n.to_string(), desc: desc.clone(), section: section.clone(), body: Vec::new(), line: ln });
            current = Some(tasks.len() - 1);
        }
    }
    tasks
}

pub fn parse_scripts(json: &str, hide_hooks: bool) -> Vec<Task> {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(json) else { return Vec::new() };
    let Some(obj) = v.get("scripts").and_then(|s| s.as_object()) else { return Vec::new() };
    let descs = v.get("scripts-descriptions").and_then(|s| s.as_object());
    let hooks = ["pre-", "post-"];
    let mut out = Vec::new();
    let line_of = |name: &str| json.find(&format!("\"{name}\"")).map(|i| json[..i].matches('\n').count()).unwrap_or(0);
    for (name, body) in obj {
        if hide_hooks && hooks.iter().any(|h| name.starts_with(h)) {
            continue;
        }
        let body: Vec<String> = match body {
            serde_json::Value::String(s) => vec![s.clone()],
            serde_json::Value::Array(a) => a.iter().filter_map(|x| x.as_str().map(|s| s.to_string())).collect(),
            _ => Vec::new(),
        };
        let desc = descs.and_then(|d| d.get(name)).and_then(|d| d.as_str()).map(|s| s.to_string());
        out.push(Task { name: name.clone(), desc, section: None, body, line: line_of(name) });
    }
    out
}

fn search_dirs(root: &Path) -> Vec<PathBuf> {
    let mut dirs = vec![root.to_path_buf()];
    if root.join(".git").exists() {
        return dirs;
    }
    let mut cur = root.parent();
    while let Some(d) = cur {
        dirs.push(d.to_path_buf());
        if d.join(".git").exists() || dirs.len() > 5 {
            break;
        }
        cur = d.parent();
    }
    if !dirs.last().is_some_and(|d| d.join(".git").exists()) {
        dirs.truncate(1);
    }
    dirs
}

fn label_for(root: &Path, file: &Path) -> String {
    let name = file.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    match file.parent() {
        Some(p) if p == root => name,
        Some(p) => format!("{}/{name}", p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default()),
        None => name,
    }
}

pub fn discover(root: &Path) -> Vec<TaskGroup> {
    let mut groups = Vec::new();
    let mut seen_npm = false;
    for dir in search_dirs(root) {
        for n in ["Makefile", "makefile", "GNUmakefile"] {
            let f = dir.join(n);
            if let Ok(src) = std::fs::read_to_string(&f) {
                let tasks = parse_makefile(&src);
                if !tasks.is_empty() {
                    groups.push(TaskGroup { source: Source::Make, label: label_for(root, &f), file: f, dir: dir.clone(), tasks });
                }
                break;
            }
        }
        let cf = dir.join("composer.json");
        if let Ok(src) = std::fs::read_to_string(&cf) {
            let tasks = parse_scripts(&src, true);
            if !tasks.is_empty() {
                groups.push(TaskGroup { source: Source::Composer, label: label_for(root, &cf), file: cf, dir: dir.clone(), tasks });
            }
        }
        let pf = dir.join("package.json");
        if !seen_npm && let Ok(src) = std::fs::read_to_string(&pf) {
            let tasks = parse_scripts(&src, false);
            if !tasks.is_empty() {
                seen_npm = true;
                let pm = if dir.join("pnpm-lock.yaml").exists() {
                    "pnpm"
                } else if dir.join("yarn.lock").exists() {
                    "yarn"
                } else if dir.join("bun.lockb").exists() || dir.join("bun.lock").exists() {
                    "bun"
                } else {
                    "npm"
                };
                groups.push(TaskGroup { source: Source::Npm(pm.into()), label: label_for(root, &pf), file: pf, dir: dir.clone(), tasks });
            }
        }
    }
    groups.sort_by_key(|g| match g.source {
        Source::Make => 0,
        Source::Composer => 1,
        Source::Npm(_) => 2,
    });
    groups
}

pub fn command_for(root: &Path, g: &TaskGroup, t: &Task, args: &str) -> String {
    let args = args.trim();
    let tail = if args.is_empty() { String::new() } else { format!(" {args}") };
    let cd = if g.dir == root { String::new() } else { format!("cd {} && ", shell_quote(&g.dir.to_string_lossy())) };
    match &g.source {
        Source::Make => format!("{cd}make {}{tail}", shell_quote(&t.name)),
        Source::Composer => format!("{cd}composer run-script {}{}", shell_quote(&t.name), if args.is_empty() { String::new() } else { format!(" -- {args}") }),
        Source::Npm(pm) => {
            let sep = if pm == "npm" && !args.is_empty() { " --" } else { "" };
            format!("{cd}{pm} run {}{sep}{tail}", shell_quote(&t.name))
        }
    }
}

pub struct TasksView {
    root: PathBuf,
    groups: Vec<TaskGroup>,
    collapsed: HashSet<usize>,
    filter: Entity<Editor>,
    args: Entity<Editor>,
    selected: Option<(usize, usize)>,
    pub running: HashSet<String>,
    _subs: Vec<Subscription>,
}

impl EventEmitter<ToolEvent> for TasksView {}

impl Focusable for TasksView {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.filter.focus_handle(cx)
    }
}

impl TasksView {
    pub fn new(root: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let filter = cx.new(|cx| Editor::single_line("Filter tasks", cx));
        let args = cx.new(|cx| Editor::single_line("arguments, e.g. s=api", cx));
        let subs = vec![
            cx.subscribe_in(&filter, window, |this, _, ev: &EditorEvent, _, cx| match ev {
                EditorEvent::Edited => cx.notify(),
                EditorEvent::Up => this.move_sel(-1, cx),
                EditorEvent::Down => this.move_sel(1, cx),
                EditorEvent::Submit => this.run_selected(cx),
                _ => {}
            }),
            cx.subscribe_in(&args, window, |this, _, ev: &EditorEvent, _, cx| match ev {
                EditorEvent::Submit => this.run_selected(cx),
                EditorEvent::Edited => cx.notify(),
                _ => {}
            }),
            cx.observe(&args, |_, _, cx| cx.notify()),
        ];
        let mut v = Self { root, groups: Vec::new(), collapsed: HashSet::new(), filter, args, selected: None, running: HashSet::new(), _subs: subs };
        v.reload(cx);
        v
    }

    pub fn is_task_file(path: &Path) -> bool {
        matches!(path.file_name().and_then(|n| n.to_str()), Some("Makefile" | "makefile" | "GNUmakefile" | "composer.json" | "package.json"))
    }

    pub fn reload(&mut self, cx: &mut Context<Self>) {
        let prev = self.selected.and_then(|(g, t)| Some((self.groups.get(g)?.file.clone(), self.groups.get(g)?.tasks.get(t)?.name.clone())));
        self.groups = discover(&self.root);
        self.selected = prev.and_then(|(f, n)| {
            let g = self.groups.iter().position(|g| g.file == f)?;
            Some((g, self.groups[g].tasks.iter().position(|t| t.name == n)?))
        });
        cx.notify();
    }

    fn visible(&self, cx: &App) -> Vec<(usize, usize)> {
        let q = self.filter.read(cx).text().trim().to_lowercase();
        let mut out = Vec::new();
        for (gi, g) in self.groups.iter().enumerate() {
            if q.is_empty() && self.collapsed.contains(&gi) {
                continue;
            }
            for (ti, t) in g.tasks.iter().enumerate() {
                if q.is_empty() || t.name.to_lowercase().contains(&q) || t.desc.as_deref().unwrap_or("").to_lowercase().contains(&q) {
                    out.push((gi, ti));
                }
            }
        }
        out
    }

    fn move_sel(&mut self, d: isize, cx: &mut Context<Self>) {
        let vis = self.visible(cx);
        if vis.is_empty() {
            return;
        }
        let pos = self.selected.and_then(|s| vis.iter().position(|x| *x == s)).map(|p| p as isize).unwrap_or(-1);
        self.selected = Some(vis[(pos + d).clamp(0, vis.len() as isize - 1) as usize]);
        cx.notify();
    }

    fn command(&self, g: usize, t: usize, cx: &App) -> Option<String> {
        let group = self.groups.get(g)?;
        let task = group.tasks.get(t)?;
        let args = if self.selected == Some((g, t)) { self.args.read(cx).text().to_string() } else { String::new() };
        Some(command_for(&self.root, group, task, &args))
    }

    fn run(&mut self, g: usize, t: usize, cx: &mut Context<Self>) {
        if let Some(cmd) = self.command(g, t, cx) {
            cx.emit(ToolEvent::Run(cmd));
        }
    }

    fn run_selected(&mut self, cx: &mut Context<Self>) {
        if let Some((g, t)) = self.selected {
            self.run(g, t, cx);
        }
    }

    fn select(&mut self, sel: (usize, usize), cx: &mut Context<Self>) {
        if self.selected != Some(sel) {
            self.selected = Some(sel);
            self.args.update(cx, |e, cx| e.set_text("", cx));
        }
        cx.notify();
    }

    fn details(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = cx.theme().clone();
        let (gi, ti) = self.selected?;
        let g = self.groups.get(gi)?;
        let task = g.tasks.get(ti)?.clone();
        let cmd = self.command(gi, ti, cx)?;
        let file = g.file.clone();
        let line = task.line;
        let root = self.root.clone();
        Some(
            div()
                .flex()
                .flex_col()
                .flex_none()
                .gap(px(8.))
                .p(px(10.))
                .border_t_1()
                .border_color(t.line)
                .bg(t.bg2)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(div().font_family(MONO_FONT).text_size(px(12.5)).font_weight(FontWeight::SEMIBOLD).child(task.name.clone()))
                        .child(spacer())
                        .child(icon_button("task-open", "code", cx).on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                            let rel = file.strip_prefix(&root).map(|r| r.to_string_lossy().to_string()).unwrap_or_else(|_| file.to_string_lossy().to_string());
                            cx.emit(ToolEvent::OpenAction { action: "Closure".into(), path: Some(format!("{rel}:{}", line + 1)) });
                        }))),
                )
                .when_some(task.desc.clone(), |d, desc| d.child(div().text_size(px(12.)).text_color(t.tx2).child(desc)))
                .when(!task.body.is_empty(), |d| {
                    d.child(
                        div()
                            .flex()
                            .flex_col()
                            .max_h(px(110.))
                            .overflow_hidden()
                            .p(px(8.))
                            .rounded(px(6.))
                            .bg(t.bg)
                            .border_1()
                            .border_color(t.line)
                            .font_family(MONO_FONT)
                            .text_size(px(11.))
                            .line_height(px(16.))
                            .text_color(t.tx2)
                            .children(task.body.iter().take(6).map(|l| div().whitespace_nowrap().child(l.clone())))
                            .when(task.body.len() > 6, |d| d.child(div().text_color(t.tx3).child(format!("… {} more", task.body.len() - 6)))),
                    )
                })
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(
                            div()
                                .flex()
                                .flex_1()
                                .min_w_0()
                                .items_center()
                                .h(px(26.))
                                .px(px(8.))
                                .rounded(px(6.))
                                .bg(t.bg)
                                .border_1()
                                .border_color(t.line2)
                                .child(div().flex_1().min_w_0().child(self.args.clone())),
                        )
                        .child(button("task-run", "", ButtonKind::Primary, true, cx).child(icon_sized("play", 12., t.ac_tx)).child("Run").on_click(cx.listener(
                            move |v, _: &ClickEvent, _, cx| v.run(gi, ti, cx),
                        ))),
                )
                .child(div().font_family(MONO_FONT).text_size(px(10.5)).text_color(t.tx3).overflow_hidden().whitespace_nowrap().child(format!("$ {cmd}")))
                .into_any_element(),
        )
    }
}

impl Render for TasksView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.theme().clone();
        let q = self.filter.read(cx).text().trim().to_lowercase();
        let mut list = div().id("tasks-list").flex().flex_col().flex_1().min_h_0().overflow_y_scroll().py(px(4.));
        let vis = self.visible(cx);
        for (gi, g) in self.groups.iter().enumerate() {
            let open = !q.is_empty() || !self.collapsed.contains(&gi);
            let count = g.tasks.len();
            let (ic, kind) = match &g.source {
                Source::Make => ("terminal", "make".to_string()),
                Source::Composer => ("box", "composer".to_string()),
                Source::Npm(pm) => ("blocks", pm.clone()),
            };
            if !q.is_empty() && !vis.iter().any(|(g2, _)| *g2 == gi) {
                continue;
            }
            list = list.child(
                div()
                    .id(("tg", gi))
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(6.))
                    .h(px(28.))
                    .px(px(8.))
                    .cursor_pointer()
                    .hover(|s| s.bg(t.bg3))
                    .on_click(cx.listener(move |v, _: &ClickEvent, _, cx| {
                        if !v.collapsed.remove(&gi) {
                            v.collapsed.insert(gi);
                        }
                        cx.notify();
                    }))
                    .child(icon_sized(if open { "chevd" } else { "chevr" }, 12., t.tx3))
                    .child(icon_sized(ic, 14., t.ac))
                    .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_size(px(12.5)).font_weight(FontWeight::MEDIUM).child(g.label.clone()))
                    .child(div().text_size(px(11.)).text_color(t.tx3).child(format!("{kind} · {count}"))),
            );
            if !open {
                continue;
            }
            let mut last_section: Option<String> = None;
            for (ti, task) in g.tasks.iter().enumerate() {
                if !vis.contains(&(gi, ti)) {
                    continue;
                }
                if q.is_empty() && task.section.is_some() && task.section != last_section {
                    last_section = task.section.clone();
                    list = list.child(div().flex_none().pl(px(30.)).pt(px(6.)).pb(px(2.)).text_size(px(10.5)).font_weight(FontWeight::SEMIBOLD).text_color(t.tx3).child(task.section.clone().unwrap_or_default().to_uppercase()));
                }
                let on = self.selected == Some((gi, ti));
                let cmd = command_for(&self.root, g, task, "");
                let running = self.running.contains(&cmd);
                let group: gpui::SharedString = format!("task-{gi}-{ti}").into();
                list = list.child(
                    div()
                        .id(("task", gi * 10_000 + ti))
                        .group(group.clone())
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(px(8.))
                        .min_h(px(26.))
                        .py(px(3.))
                        .mx(px(4.))
                        .pl(px(26.))
                        .pr(px(4.))
                        .rounded(px(5.))
                        .cursor_pointer()
                        .when(on, |d| d.bg(t.acw))
                        .when(!on, |d| d.hover(|s| s.bg(t.bg4)))
                        .on_click(cx.listener(move |v, ev: &ClickEvent, window, cx| {
                            v.select((gi, ti), cx);
                            if ev.click_count() >= 2 {
                                v.run(gi, ti, cx);
                            } else {
                                window.focus(&v.filter.focus_handle(cx), cx);
                            }
                        }))
                        .child(if running {
                            div().size(px(14.)).flex().items_center().justify_center().child(div().size(px(7.)).rounded_full().bg(t.ok)).into_any_element()
                        } else {
                            icon_sized("play", 12., t.tx3).into_any_element()
                        })
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .flex_1()
                                .min_w_0()
                                .child(div().font_family(MONO_FONT).text_size(px(12.)).text_color(t.tx).overflow_hidden().whitespace_nowrap().child(task.name.clone()))
                                .when_some(task.desc.clone(), |d, desc| d.child(div().text_size(px(11.)).text_color(t.tx3).overflow_hidden().whitespace_nowrap().child(desc))),
                        )
                        .child(
                            div()
                                .id(("task-run", gi * 10_000 + ti))
                                .invisible()
                                .group_hover(group.clone(), |s| s.visible())
                                .size(px(22.))
                                .flex_none()
                                .rounded(px(4.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .hover(|s| s.bg(t.bg3))
                                .on_click(cx.listener(move |v, _: &ClickEvent, _, cx| {
                                    cx.stop_propagation();
                                    v.run(gi, ti, cx);
                                }))
                                .child(icon_sized("play", 13., t.ok)),
                        ),
                );
            }
        }
        if self.groups.is_empty() {
            list = list.child(div().p(px(14.)).text_size(px(12.)).text_color(t.tx3).child("No Makefile, composer.json scripts or package.json scripts found in this project or its repository root."));
        }
        let details = self.details(cx);
        div()
            .flex()
            .flex_col()
            .size_full()
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(4.))
                    .h(px(34.))
                    .pl(px(12.))
                    .pr(px(6.))
                    .text_size(px(11.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(t.tx2)
                    .child("TASKS")
                    .child(spacer())
                    .child(icon_button("tasks-reload", "restart", cx).on_click(cx.listener(|v, _: &ClickEvent, _, cx| v.reload(cx)))),
            )
            .child(
                div().flex_none().px(px(8.)).pb(px(6.)).child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .h(px(26.))
                        .px(px(8.))
                        .rounded(px(6.))
                        .bg(t.bg)
                        .border_1()
                        .border_color(t.line2)
                        .child(icon_sized("search", 12., t.tx3))
                        .child(div().flex_1().min_w_0().child(self.filter.clone())),
                ),
            )
            .child(list)
            .children(details)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_both_makefile_styles() {
        let src = "SHELL := /bin/bash\n.PHONY: up down\nCOMPOSE := docker compose\n\nhelp: ## Show commands\n\t@awk x\n\ninit: env build ## First-time setup\n\nwait-db:\n\t@until true; do sleep 1; done\n\n######### Basic Docker utilities\n# Use compose to run\nup:\n\tdocker compose up -d\n# Down containers\ndown:\n\tdocker compose down\n%.o: %.c\n\tcc\nlogs: ## Follow logs, e.g. make logs s=api\n\t$(COMPOSE) logs -f $(s)\n";
        let t = parse_makefile(src);
        let names: Vec<&str> = t.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(names, vec!["help", "init", "wait-db", "up", "down", "logs"]);
        assert_eq!(t[0].desc.as_deref(), Some("Show commands"));
        assert_eq!(t[2].desc, None);
        assert_eq!(t[3].desc.as_deref(), Some("Use compose to run"));
        assert_eq!(t[3].section.as_deref(), Some("Basic Docker utilities"));
        assert_eq!(t[3].body, vec!["docker compose up -d"]);
        assert_eq!(t[5].section.as_deref(), Some("Basic Docker utilities"));
    }

    #[test]
    fn builds_commands() {
        let root = Path::new("/r/apps/api");
        let g = TaskGroup { source: Source::Make, file: "/r/Makefile".into(), dir: "/r".into(), label: "r/Makefile".into(), tasks: vec![] };
        let t = Task { name: "logs".into(), desc: None, section: None, body: vec![], line: 0 };
        assert_eq!(command_for(root, &g, &t, "s=api"), "cd /r && make logs s=api");
        let g = TaskGroup { source: Source::Npm("npm".into()), file: "/r/apps/api/package.json".into(), dir: root.into(), label: "package.json".into(), tasks: vec![] };
        assert_eq!(command_for(root, &g, &t, "--watch"), "npm run logs -- --watch");
        let s = parse_scripts(r#"{"scripts":{"test":["@php artisan test"],"post-update-cmd":["x"]},"scripts-descriptions":{"test":"Run tests"}}"#, true);
        assert_eq!(s.len(), 1);
        assert_eq!(s[0].desc.as_deref(), Some("Run tests"));
    }
}
