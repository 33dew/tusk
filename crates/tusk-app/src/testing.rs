use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use gpui::{
    AnyElement, App, AppContext, ClickEvent, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight, InteractiveElement,
    IntoElement, ParentElement, Render, ScrollStrategy, StatefulInteractiveElement, Styled, Subscription, Task, UniformListScrollHandle,
    Window, div, prelude::FluentBuilder, px, uniform_list,
};

use crate::editor::{Editor, EditorEvent};
use crate::laravel::{ToolEvent, shell_quote};
use crate::theme::{ActiveTheme, MONO_FONT, Theme};
use crate::ui::{ButtonKind, Tone, button, checkbox, chip, icon_button, icon_sized, kbd, spacer};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Status {
    NotRun,
    Running,
    Passed,
    Failed,
    Skipped,
}

impl Status {
    fn rank(self) -> u8 {
        match self {
            Status::Failed => 5,
            Status::Running => 4,
            Status::Passed => 2,
            Status::Skipped => 1,
            Status::NotRun => 0,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Case {
    pub name: String,
    pub filter: String,
    pub line: usize,
    pub status: Status,
    pub time: Option<f64>,
    pub message: Option<String>,
    pub datasets: usize,
}

#[derive(Clone, Debug)]
pub struct TestFile {
    pub path: PathBuf,
    pub rel: String,
    pub label: String,
    pub cases: Vec<Case>,
    pub open: bool,
}

impl TestFile {
    fn status(&self) -> Status {
        let mut s = Status::NotRun;
        let mut any_passed = false;
        for c in &self.cases {
            if c.status == Status::Passed {
                any_passed = true;
            }
            if c.status.rank() > s.rank() {
                s = c.status;
            }
        }
        if s == Status::Skipped && any_passed { Status::Passed } else { s }
    }

    fn time(&self) -> Option<f64> {
        let ts: Vec<f64> = self.cases.iter().filter_map(|c| c.time).collect();
        (!ts.is_empty()).then(|| ts.iter().sum())
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Runner {
    Pest,
    PhpUnit,
}

#[derive(Clone, PartialEq, Eq)]
enum Scope {
    All,
    File(usize),
    Case(usize, usize),
    Failed,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Row {
    File(usize),
    Case(usize, usize),
}

pub fn detect_runner(root: &Path) -> Option<Runner> {
    if root.join("vendor/bin/pest").exists() {
        Some(Runner::Pest)
    } else if root.join("vendor/bin/phpunit").exists() {
        Some(Runner::PhpUnit)
    } else {
        None
    }
}

fn package_version(root: &Path, name: &str) -> Option<String> {
    let s = std::fs::read_to_string(root.join("vendor/composer/installed.json")).ok()?;
    let v: serde_json::Value = serde_json::from_str(&s).ok()?;
    let pkgs = v.get("packages").and_then(|p| p.as_array()).or_else(|| v.as_array())?;
    pkgs.iter()
        .find(|p| p.get("name").and_then(|n| n.as_str()) == Some(name))
        .and_then(|p| p.get("version").and_then(|v| v.as_str()))
        .map(|v| v.trim_start_matches('v').to_string())
}

fn unquote(s: &str) -> String {
    s.replace("\\'", "'").replace("\\\"", "\"")
}

pub fn discover_file(src: &str, runner: Runner) -> Vec<Case> {
    let mut out = Vec::new();
    let case = |name: String, filter: String, line: usize| Case { name, filter, line, status: Status::NotRun, time: None, message: None, datasets: 0 };
    if runner == Runner::Pest || src.contains("it(") || src.contains("test(") {
        let re = regex::Regex::new(r#"^\s*(?:->)?\s*(it|test|describe)\(\s*(?:'((?:[^'\\]|\\.)*)'|"((?:[^"\\]|\\.)*)")"#).unwrap();
        let mut stack: Vec<(String, i32)> = Vec::new();
        let mut depth: i32 = 0;
        for (ln, line) in src.lines().enumerate() {
            if let Some(c) = re.captures(line) {
                let kind = &c[1];
                let desc = unquote(c.get(2).or(c.get(3)).map(|m| m.as_str()).unwrap_or(""));
                let prefix: String = stack.iter().map(|(d, _)| format!("`{d}` → ")).collect();
                match kind {
                    "describe" => stack.push((desc, depth)),
                    "it" => out.push(case(format!("{prefix}it {desc}"), desc, ln)),
                    _ => out.push(case(format!("{prefix}{desc}"), desc, ln)),
                }
            }
            for ch in line.chars() {
                match ch {
                    '{' => depth += 1,
                    '}' => {
                        depth -= 1;
                        while stack.last().is_some_and(|(_, d)| depth <= *d) {
                            stack.pop();
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    if out.is_empty() {
        let re = regex::Regex::new(r"(?m)^\s*(?:#\[Test\][^\n]*\n\s*)?(?:#\[[^\n]*\n\s*)*public\s+function\s+(\w+)\s*\(").unwrap();
        let attr = regex::Regex::new(r"#\[(?:\\?PHPUnit\\Framework\\Attributes\\)?Test\]").unwrap();
        for c in re.captures_iter(src) {
            let m = c.get(0).unwrap();
            let name = c[1].to_string();
            if name.starts_with("test") || attr.is_match(m.as_str()) {
                let line = src[..c.get(1).unwrap().start()].matches('\n').count();
                out.push(case(name.clone(), name, line));
            }
        }
    }
    out
}

pub fn discover(root: &Path, runner: Runner) -> Vec<TestFile> {
    let mut files = Vec::new();
    let dir = root.join("tests");
    for e in ignore::WalkBuilder::new(&dir).build().flatten() {
        let p = e.path();
        let name = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        if !name.ends_with("Test.php") {
            continue;
        }
        let Ok(src) = std::fs::read_to_string(p) else { continue };
        let rel = p.strip_prefix(root).map(|r| r.to_string_lossy().to_string()).unwrap_or_else(|_| p.to_string_lossy().to_string());
        let label = rel.trim_start_matches("tests/").trim_end_matches(".php").to_string();
        files.push(TestFile { path: p.to_path_buf(), rel, label, cases: discover_file(&src, runner), open: false });
    }
    files.sort_by(|a, b| a.label.cmp(&b.label));
    files
}

#[derive(Debug, Clone)]
pub struct CaseResult {
    pub file: String,
    pub name: String,
    pub status: Status,
    pub time: f64,
    pub message: Option<String>,
}

pub fn parse_junit(xml: &str, root: &Path) -> Vec<CaseResult> {
    let Ok(doc) = roxmltree::Document::parse(xml) else { return Vec::new() };
    let mut out = Vec::new();
    for tc in doc.descendants().filter(|n| n.has_tag_name("testcase")) {
        let name = tc.attribute("name").unwrap_or_default().to_string();
        let file_attr = tc.attribute("file").unwrap_or_default();
        let file_path = file_attr.split("::").next().unwrap_or(file_attr);
        let file = Path::new(file_path).strip_prefix(root).map(|p| p.to_string_lossy().to_string()).unwrap_or_else(|_| file_path.to_string());
        let mut status = Status::Passed;
        let mut message = None;
        for ch in tc.children().filter(|c| c.is_element()) {
            match ch.tag_name().name() {
                "failure" | "error" => {
                    status = Status::Failed;
                    let text = ch.text().unwrap_or_default();
                    let text = text.strip_prefix(name.as_str()).unwrap_or(text);
                    message = Some(text.trim().to_string());
                }
                "skipped" => status = Status::Skipped,
                _ => {}
            }
        }
        out.push(CaseResult { file, name, status, time: tc.attribute("time").and_then(|t| t.parse().ok()).unwrap_or(0.), message });
    }
    out
}

fn base_name(result: &str) -> &str {
    match result.find(" with data set ") {
        Some(i) => &result[..i],
        None => result,
    }
}

pub fn apply_results(files: &mut [TestFile], results: &[CaseResult]) {
    let mut touched: std::collections::HashSet<(usize, usize)> = std::collections::HashSet::new();
    for r in results {
        let Some(fi) = files.iter().position(|f| f.rel == r.file || r.file.ends_with(&f.rel)) else { continue };
        let f = &mut files[fi];
        let base = base_name(&r.name);
        let ci = match f.cases.iter().position(|c| c.name == r.name || c.name == base) {
            Some(i) => i,
            None => {
                let filter = base.trim_start_matches("it ").to_string();
                f.cases.push(Case { name: base.to_string(), filter, line: 0, status: Status::NotRun, time: None, message: None, datasets: 0 });
                f.cases.len() - 1
            }
        };
        let c = &mut f.cases[ci];
        if touched.insert((fi, ci)) {
            c.status = r.status;
            c.time = Some(r.time);
            c.message = r.message.clone();
            c.datasets = 0;
        } else {
            if r.status.rank() > c.status.rank() || c.status == Status::Skipped {
                c.status = r.status;
            }
            c.time = Some(c.time.unwrap_or(0.) + r.time);
            if c.message.is_none() {
                c.message = r.message.clone();
            }
        }
        if r.name != base {
            c.datasets += 1;
        }
    }
}

fn regex_escape(s: &str) -> String {
    let mut o = String::new();
    for ch in s.chars() {
        if r".*+?()[]{}|^$\/#".contains(ch) {
            o.push('\\');
        }
        o.push(ch);
    }
    o
}

pub fn error_location(msg: &str, root: &Path) -> Option<(PathBuf, usize)> {
    let re = regex::Regex::new(r"(/[^\s:]+\.php|[\w./-]+\.php):(\d+)").unwrap();
    for c in re.captures_iter(msg) {
        let p = PathBuf::from(&c[1]);
        let abs = if p.is_absolute() { p } else { root.join(p) };
        if abs.components().any(|c| c.as_os_str() == "vendor") {
            continue;
        }
        if abs.is_file() {
            return Some((abs, c[2].parse().unwrap_or(1)));
        }
    }
    None
}

fn status_icon(t: &Theme, s: Status, size: f32) -> AnyElement {
    match s {
        Status::Passed => icon_sized("check", size, t.ok).into_any_element(),
        Status::Failed => icon_sized("x", size, t.err).into_any_element(),
        Status::Skipped => icon_sized("minus", size, t.warn).into_any_element(),
        Status::Running => icon_sized("clock", size, t.ac).into_any_element(),
        Status::NotRun => div()
            .size(px(size))
            .flex()
            .items_center()
            .justify_center()
            .child(div().size(px(size * 0.55)).rounded_full().border_1().border_color(t.tx3))
            .into_any_element(),
    }
}

fn fmt_time(s: f64) -> String {
    if s >= 1. { format!("{s:.2} s") } else { format!("{:.0} ms", (s * 1000.).max(0.)) }
}

pub struct TestsView {
    root: PathBuf,
    runner: Option<Runner>,
    version: Option<String>,
    files: Vec<TestFile>,
    rows: Vec<Row>,
    filter: Entity<Editor>,
    failed_only: bool,
    selected: Option<Row>,
    running: Option<Scope>,
    last_scope: Scope,
    started: Option<Instant>,
    duration: Option<f64>,
    exit_code: Option<i32>,
    output: String,
    pid: Arc<Mutex<Option<u32>>>,
    pub watch: bool,
    scroll: UniformListScrollHandle,
    _task: Option<Task<()>>,
    _tick: Option<Task<()>>,
    _subs: Vec<Subscription>,
}

impl EventEmitter<ToolEvent> for TestsView {}

impl Focusable for TestsView {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.filter.focus_handle(cx)
    }
}

impl TestsView {
    pub fn new(root: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let filter = cx.new(|cx| Editor::single_line("Filter tests", cx));
        let subs = vec![cx.subscribe_in(&filter, window, |this, _, ev: &EditorEvent, _, cx| match ev {
            EditorEvent::Edited => this.refilter(cx),
            EditorEvent::Up => this.move_sel(-1, cx),
            EditorEvent::Down => this.move_sel(1, cx),
            EditorEvent::Submit => this.run_selected(cx),
            _ => {}
        })];
        let runner = detect_runner(&root);
        let version = match runner {
            Some(Runner::Pest) => package_version(&root, "pestphp/pest"),
            Some(Runner::PhpUnit) => package_version(&root, "phpunit/phpunit"),
            None => None,
        };
        let mut v = Self {
            root,
            runner,
            version,
            files: Vec::new(),
            rows: Vec::new(),
            filter,
            failed_only: false,
            selected: None,
            running: None,
            last_scope: Scope::All,
            started: None,
            duration: None,
            exit_code: None,
            output: String::new(),
            pid: Arc::new(Mutex::new(None)),
            watch: false,
            scroll: UniformListScrollHandle::new(),
            _task: None,
            _tick: None,
            _subs: subs,
        };
        v.rediscover(cx);
        v
    }

    pub fn rediscover(&mut self, cx: &mut Context<Self>) {
        let Some(runner) = self.runner else { return };
        let mut fresh = discover(&self.root, runner);
        for f in &mut fresh {
            if let Some(old) = self.files.iter().find(|o| o.rel == f.rel) {
                f.open = old.open;
                for c in &mut f.cases {
                    if let Some(oc) = old.cases.iter().find(|oc| oc.name == c.name) {
                        c.status = oc.status;
                        c.time = oc.time;
                        c.message = oc.message.clone();
                        c.datasets = oc.datasets;
                    }
                }
            }
        }
        self.files = fresh;
        self.refilter(cx);
    }

    fn refilter(&mut self, cx: &mut Context<Self>) {
        let q = self.filter.read(cx).text().trim().to_lowercase();
        let mut rows = Vec::new();
        for (fi, f) in self.files.iter().enumerate() {
            let file_hit = q.is_empty() || f.label.to_lowercase().contains(&q);
            let cases: Vec<usize> = f
                .cases
                .iter()
                .enumerate()
                .filter(|(_, c)| !self.failed_only || c.status == Status::Failed)
                .filter(|(_, c)| file_hit || c.name.to_lowercase().contains(&q))
                .map(|(i, _)| i)
                .collect();
            if cases.is_empty() && (self.failed_only || !file_hit) {
                continue;
            }
            rows.push(Row::File(fi));
            if f.open || !q.is_empty() || self.failed_only {
                rows.extend(cases.into_iter().map(|ci| Row::Case(fi, ci)));
            }
        }
        self.rows = rows;
        if self.selected.is_some_and(|s| !self.rows.contains(&s)) {
            self.selected = None;
        }
        cx.notify();
    }

    fn move_sel(&mut self, d: isize, cx: &mut Context<Self>) {
        if self.rows.is_empty() {
            return;
        }
        let pos = self.selected.and_then(|s| self.rows.iter().position(|r| *r == s)).map(|p| p as isize).unwrap_or(-1);
        let next = (pos + d).clamp(0, self.rows.len() as isize - 1) as usize;
        self.selected = Some(self.rows[next]);
        self.scroll.scroll_to_item(next, ScrollStrategy::Nearest);
        cx.notify();
    }

    fn toggle_file(&mut self, fi: usize, cx: &mut Context<Self>) {
        if let Some(f) = self.files.get_mut(fi) {
            f.open = !f.open;
        }
        self.refilter(cx);
    }

    fn run_selected(&mut self, cx: &mut Context<Self>) {
        match self.selected {
            Some(Row::File(fi)) => self.run(Scope::File(fi), cx),
            Some(Row::Case(fi, ci)) => self.run(Scope::Case(fi, ci), cx),
            None => self.run(Scope::All, cx),
        }
    }

    pub fn on_saved(&mut self, path: &Path, cx: &mut Context<Self>) {
        if !self.watch || self.running.is_some() {
            return;
        }
        if let Some(fi) = self.files.iter().position(|f| f.path == path) {
            self.rediscover(cx);
            self.run(Scope::File(fi), cx);
        } else if path.extension().is_some_and(|e| e == "php") {
            let scope = self.last_scope.clone();
            self.run(scope, cx);
        }
    }

    fn command(&self, scope: &Scope, junit: &Path) -> Option<String> {
        let bin = match self.runner? {
            Runner::Pest => "vendor/bin/pest",
            Runner::PhpUnit => "vendor/bin/phpunit",
        };
        let mut parts = vec!["exec".to_string(), bin.to_string(), "--colors=never".to_string()];
        match scope {
            Scope::All => {}
            Scope::File(fi) => parts.push(shell_quote(&self.files.get(*fi)?.rel)),
            Scope::Case(fi, ci) => {
                let f = self.files.get(*fi)?;
                let c = f.cases.get(*ci)?;
                parts.push(shell_quote(&f.rel));
                parts.push(format!("--filter={}", shell_quote(&regex_escape(&c.filter))));
            }
            Scope::Failed => {
                let names: Vec<String> = self.files.iter().flat_map(|f| f.cases.iter()).filter(|c| c.status == Status::Failed).map(|c| regex_escape(&c.filter)).collect();
                if names.is_empty() {
                    return None;
                }
                parts.push(format!("--filter={}", shell_quote(&format!("({})", names.join("|")))));
            }
        }
        parts.push(format!("--log-junit={}", shell_quote(&junit.to_string_lossy())));
        Some(parts.join(" "))
    }

    fn run(&mut self, scope: Scope, cx: &mut Context<Self>) {
        if self.running.is_some() {
            return;
        }
        let junit = std::env::temp_dir().join(format!("tusk-junit-{}.xml", std::process::id()));
        let _ = std::fs::remove_file(&junit);
        let Some(cmd) = self.command(&scope, &junit) else { return };
        for (fi, f) in self.files.iter_mut().enumerate() {
            for (ci, c) in f.cases.iter_mut().enumerate() {
                let hit = match &scope {
                    Scope::All => true,
                    Scope::File(x) => *x == fi,
                    Scope::Case(x, y) => *x == fi && *y == ci,
                    Scope::Failed => c.status == Status::Failed,
                };
                if hit {
                    c.status = Status::Running;
                }
            }
        }
        self.running = Some(scope.clone());
        self.last_scope = scope;
        self.started = Some(Instant::now());
        self.output = format!("$ {}\n", cmd.trim_start_matches("exec "));
        self._tick = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(std::time::Duration::from_millis(250)).await;
                let alive = this
                    .update(cx, |v, cx| {
                        cx.notify();
                        v.running.is_some()
                    })
                    .unwrap_or(false);
                if !alive {
                    break;
                }
            }
        }));
        let root = self.root.clone();
        let pid = self.pid.clone();
        self._task = Some(cx.spawn(async move |this, cx| {
            let work = cx.background_executor().spawn(async move {
                let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".into());
                let child = Command::new(shell)
                    .arg("-lc")
                    .arg(&cmd)
                    .current_dir(&root)
                    .env("NO_COLOR", "1")
                    .env_remove("AI_AGENT")
                    .env_remove("CLAUDECODE")
                    .stdin(Stdio::null())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped())
                    .spawn();
                let res = match child {
                    Ok(child) => {
                        *pid.lock().unwrap() = Some(child.id());
                        let out = child.wait_with_output();
                        *pid.lock().unwrap() = None;
                        match out {
                            Ok(o) => {
                                let mut text = String::from_utf8_lossy(&o.stdout).into_owned();
                                let err = String::from_utf8_lossy(&o.stderr);
                                if !err.trim().is_empty() {
                                    text.push_str(&err);
                                }
                                (text, o.status.code())
                            }
                            Err(e) => (e.to_string(), None),
                        }
                    }
                    Err(e) => (format!("Could not start test runner: {e}"), None),
                };
                let xml = std::fs::read_to_string(&junit).unwrap_or_default();
                let results = parse_junit(&xml, &root);
                (res, results)
            });
            let ((text, code), results) = work.await;
            let _ = this.update(cx, |v, cx| v.finish(text, code, results, cx));
        }));
        cx.notify();
    }

    fn finish(&mut self, text: String, code: Option<i32>, results: Vec<CaseResult>, cx: &mut Context<Self>) {
        apply_results(&mut self.files, &results);
        for f in &mut self.files {
            for c in &mut f.cases {
                if c.status == Status::Running {
                    c.status = Status::NotRun;
                }
            }
        }
        self.output.push_str(&text);
        self.exit_code = code;
        self.duration = self.started.map(|s| s.elapsed().as_secs_f64());
        self.running = None;
        let (passed, failed, _, _) = self.counts();
        if failed > 0 {
            if let Some(fi) = self.files.iter().position(|f| f.status() == Status::Failed) {
                self.files[fi].open = true;
                if self.selected.is_none() {
                    let ci = self.files[fi].cases.iter().position(|c| c.status == Status::Failed).unwrap_or(0);
                    self.selected = Some(Row::Case(fi, ci));
                }
            }
            cx.emit(ToolEvent::Alert(format!("{failed} test{} failed, {passed} passed", if failed == 1 { "" } else { "s" })));
        } else if results.is_empty() {
            cx.emit(ToolEvent::Alert("Test run produced no results — see output".into()));
        } else {
            cx.emit(ToolEvent::Status(format!("{passed} tests passed")));
        }
        self.refilter(cx);
    }

    fn stop(&mut self, cx: &mut Context<Self>) {
        if let Some(pid) = *self.pid.lock().unwrap() {
            let _ = Command::new("kill").arg(pid.to_string()).status();
        }
        cx.notify();
    }

    fn counts(&self) -> (usize, usize, usize, usize) {
        let (mut p, mut f, mut s, mut total) = (0, 0, 0, 0);
        for c in self.files.iter().flat_map(|f| f.cases.iter()) {
            total += 1;
            match c.status {
                Status::Passed => p += 1,
                Status::Failed => f += 1,
                Status::Skipped => s += 1,
                _ => {}
            }
        }
        (p, f, s, total)
    }

    fn open_case(&self, fi: usize, ci: Option<usize>, cx: &mut Context<Self>) {
        let Some(f) = self.files.get(fi) else { return };
        let line = ci.and_then(|ci| f.cases.get(ci)).map(|c| c.line + 1).unwrap_or(1);
        cx.emit(ToolEvent::OpenAction { action: "Closure".into(), path: Some(format!("{}:{line}", f.rel)) });
    }

    fn details(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = cx.theme().clone();
        let panel = div()
            .id("test-details")
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .h_full()
            .border_l_1()
            .border_color(t.line)
            .bg(t.bg)
            .overflow_y_scroll();
        let output_block = |title: &'static str, text: String| {
            let lines: Vec<String> = text.lines().rev().take(400).collect::<Vec<_>>().into_iter().rev().map(|s| s.to_string()).collect();
            div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(div().text_size(px(11.)).font_weight(FontWeight::SEMIBOLD).text_color(t.tx3).child(title))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .p(px(10.))
                        .rounded(px(6.))
                        .bg(t.bg2)
                        .border_1()
                        .border_color(t.line)
                        .font_family(MONO_FONT)
                        .text_size(px(11.5))
                        .line_height(px(17.))
                        .text_color(t.tx2)
                        .children(lines.into_iter().map(|l| div().whitespace_nowrap().child(if l.is_empty() { " ".to_string() } else { l }))),
                )
        };
        match self.selected {
            Some(Row::Case(fi, ci)) => {
                let Some(c) = self.files.get(fi).and_then(|f| f.cases.get(ci)).cloned() else { return panel.into_any_element() };
                let rel = self.files[fi].rel.clone();
                let (tone, label) = match c.status {
                    Status::Passed => (Tone::Ok, "passed"),
                    Status::Failed => (Tone::Err, "failed"),
                    Status::Skipped => (Tone::Warn, "skipped"),
                    Status::Running => (Tone::Accent, "running"),
                    Status::NotRun => (Tone::Neutral, "not run"),
                };
                let loc = c.message.as_deref().and_then(|m| error_location(m, &self.root));
                let root = self.root.clone();
                panel
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(12.))
                            .p(px(18.))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(10.))
                                    .child(status_icon(&t, c.status, 16.))
                                    .child(div().text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).child(c.name.clone()))
                                    .child(chip(label, tone, cx)),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.))
                                    .font_family(MONO_FONT)
                                    .text_size(px(11.5))
                                    .text_color(t.tx3)
                                    .child(format!("{rel}:{}", c.line + 1))
                                    .when_some(c.time, |d, tm| d.child("·").child(fmt_time(tm)))
                                    .when(c.datasets > 0, |d| d.child("·").child(format!("{} datasets", c.datasets))),
                            )
                            .child(
                                div()
                                    .flex()
                                    .gap(px(6.))
                                    .child(button("t-rerun", "", ButtonKind::Primary, true, cx).child(icon_sized("play", 12., t.ac_tx)).child("Run").on_click(cx.listener(
                                        move |v, _: &ClickEvent, _, cx| v.run(Scope::Case(fi, ci), cx),
                                    )))
                                    .child(button("t-open", "Open test", ButtonKind::Default, true, cx).on_click(cx.listener(move |v, _: &ClickEvent, _, cx| v.open_case(fi, Some(ci), cx))))
                                    .when_some(loc.clone(), |d, (p, line)| {
                                        let rel = p.strip_prefix(&root).map(|r| r.to_string_lossy().to_string()).unwrap_or_default();
                                        d.child(button("t-loc", format!("Go to {rel}:{line}"), ButtonKind::Default, true, cx).on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                                            cx.emit(ToolEvent::OpenAction { action: "Closure".into(), path: Some(format!("{rel}:{line}")) })
                                        })))
                                    }),
                            )
                            .when_some(c.message.clone(), |d, m| {
                                d.child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .gap(px(6.))
                                        .p(px(12.))
                                        .rounded(px(6.))
                                        .bg(t.errw)
                                        .border_1()
                                        .border_color(t.err.opacity(0.35))
                                        .font_family(MONO_FONT)
                                        .text_size(px(12.))
                                        .line_height(px(18.))
                                        .children({
                                            let vendor = m.lines().filter(|l| l.trim_start().starts_with("at ") && l.contains("vendor/")).count();
                                            let mut els: Vec<AnyElement> = m
                                                .lines()
                                                .filter(|l| !(l.trim_start().starts_with("at ") && l.contains("vendor/")))
                                                .map(|l| div().text_color(if l.trim_start().starts_with("at ") { t.tx2 } else { t.tx }).child(l.to_string()).into_any_element())
                                                .collect();
                                            if vendor > 0 {
                                                els.push(div().text_color(t.tx3).child(format!("+ {vendor} vendor frame{}", if vendor == 1 { "" } else { "s" })).into_any_element());
                                            }
                                            els
                                        }),
                                )
                            })
                            .when(c.status == Status::NotRun && c.message.is_none(), |d| {
                                d.child(div().text_size(px(12.5)).text_color(t.tx3).child("Press ↵ or Run to execute this test."))
                            }),
                    )
                    .into_any_element()
            }
            Some(Row::File(fi)) => {
                let Some(f) = self.files.get(fi).cloned() else { return panel.into_any_element() };
                let p = f.cases.iter().filter(|c| c.status == Status::Passed).count();
                let fl = f.cases.iter().filter(|c| c.status == Status::Failed).count();
                panel
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(12.))
                            .p(px(18.))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(10.))
                                    .child(status_icon(&t, f.status(), 16.))
                                    .child(div().text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).child(f.label.clone())),
                            )
                            .child(
                                div()
                                    .font_family(MONO_FONT)
                                    .text_size(px(11.5))
                                    .text_color(t.tx3)
                                    .child(format!("{} · {} tests · {p} passed · {fl} failed{}", f.rel, f.cases.len(), f.time().map(|x| format!(" · {}", fmt_time(x))).unwrap_or_default())),
                            )
                            .child(
                                div()
                                    .flex()
                                    .gap(px(6.))
                                    .child(button("t-runf", "", ButtonKind::Primary, true, cx).child(icon_sized("play", 12., t.ac_tx)).child("Run file").on_click(cx.listener(
                                        move |v, _: &ClickEvent, _, cx| v.run(Scope::File(fi), cx),
                                    )))
                                    .child(button("t-openf", "Open file", ButtonKind::Default, true, cx).on_click(cx.listener(move |v, _: &ClickEvent, _, cx| v.open_case(fi, None, cx)))),
                            )
                            .when(!self.output.is_empty(), |d| d.child(output_block("LAST RUN OUTPUT", self.output.clone()))),
                    )
                    .into_any_element()
            }
            None => panel
                .child(div().flex().flex_col().gap(px(12.)).p(px(18.)).when(!self.output.is_empty(), |d| d.child(output_block("LAST RUN OUTPUT", self.output.clone()))).when(
                    self.output.is_empty(),
                    |d| d.child(div().text_size(px(12.5)).text_color(t.tx3).child("Select a test, or run the whole suite with ⌘↵ / Run all.")),
                ))
                .into_any_element(),
        }
    }
}

impl Render for TestsView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.theme().clone();
        let (passed, failed, skipped, total) = self.counts();
        let running = self.running.is_some();
        let elapsed = if running { self.started.map(|s| s.elapsed().as_secs_f64()) } else { self.duration };
        let runner_label = match self.runner {
            Some(Runner::Pest) => format!("Pest{}", self.version.as_ref().map(|v| format!(" {v}")).unwrap_or_default()),
            Some(Runner::PhpUnit) => format!("PHPUnit{}", self.version.as_ref().map(|v| format!(" {v}")).unwrap_or_default()),
            None => "no test runner".into(),
        };
        let failed_only = self.failed_only;
        let watch = self.watch;
        let toolbar = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(10.))
            .h(px(44.))
            .px(px(12.))
            .border_b_1()
            .border_color(t.line)
            .child(icon_sized("flask", 16., t.ac))
            .child(div().text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).whitespace_nowrap().child("Tests"))
            .child(div().text_size(px(11.5)).text_color(t.tx3).whitespace_nowrap().child(runner_label))
            .child(spacer())
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(8.))
                    .text_size(px(12.))
                    .whitespace_nowrap()
                    .child(div().text_color(t.ok).child(format!("{passed} passed")))
                    .child(div().text_color(if failed > 0 { t.err } else { t.tx3 }).child(format!("{failed} failed")))
                    .when(skipped > 0, |d| d.child(div().text_color(t.warn).child(format!("{skipped} skipped"))))
                    .child(div().text_color(t.tx3).child(format!("{total} total")))
                    .when_some(elapsed, |d, e| d.child(div().text_color(t.tx3).child(format!("· {}", fmt_time(e))))),
            )
            .when(running, |d| {
                d.child(button("t-stop", "", ButtonKind::Default, true, cx).child(icon_sized("stop", 12., t.err)).child("Stop").on_click(cx.listener(|v, _: &ClickEvent, _, cx| v.stop(cx))))
            })
            .when(!running && failed > 0, |d| {
                d.child(button("t-failed", "Rerun failed", ButtonKind::Default, true, cx).on_click(cx.listener(|v, _: &ClickEvent, _, cx| v.run(Scope::Failed, cx))))
            })
            .when(!running, |d| {
                d.child(
                    button("t-all", "", ButtonKind::Primary, true, cx)
                        .child(icon_sized("play", 12., t.ac_tx))
                        .child("Run all")
                        .on_click(cx.listener(|v, _: &ClickEvent, _, cx| v.run(Scope::All, cx))),
                )
            });
        let filters = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.))
            .p(px(8.))
            .border_b_1()
            .border_color(t.line)
            .child(
                div()
                    .flex()
                    .flex_1()
                    .items_center()
                    .gap(px(8.))
                    .h(px(28.))
                    .px(px(8.))
                    .rounded(px(6.))
                    .bg(t.bg)
                    .border_1()
                    .border_color(t.line2)
                    .child(icon_sized("search", 13., t.tx3))
                    .child(div().flex_1().min_w_0().child(self.filter.clone())),
            )
            .child(
                div()
                    .id("t-failed-only")
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(5.))
                    .h(px(28.))
                    .px(px(8.))
                    .rounded(px(6.))
                    .cursor_pointer()
                    .text_size(px(12.))
                    .text_color(if failed_only { t.err } else { t.tx2 })
                    .when(failed_only, |d| d.bg(t.errw))
                    .hover(|s| s.bg(t.bg4))
                    .child(icon_sized("x", 12., if failed_only { t.err } else { t.tx3 }))
                    .child(format!("Failed {failed}"))
                    .on_click(cx.listener(|v, _: &ClickEvent, _, cx| {
                        v.failed_only = !v.failed_only;
                        v.refilter(cx);
                    })),
            )
            .child(icon_button("t-rescan", "restart", cx).on_click(cx.listener(|v, _: &ClickEvent, _, cx| v.rediscover(cx))));
        let rows = self.rows.clone();
        let files: Arc<Vec<TestFile>> = Arc::new(self.files.clone());
        let selected = self.selected;
        let list: AnyElement = if self.runner.is_none() {
            div()
                .p(px(16.))
                .text_size(px(12.5))
                .text_color(t.tx3)
                .child("No vendor/bin/pest or vendor/bin/phpunit found. Run composer install first.")
                .into_any_element()
        } else if rows.is_empty() {
            div().p(px(16.)).text_size(px(12.5)).text_color(t.tx3).child(if self.failed_only { "No failing tests" } else { "No tests found in tests/" }).into_any_element()
        } else {
            uniform_list(
                "tests",
                rows.len(),
                cx.processor(move |_v, range: std::ops::Range<usize>, _window, cx| {
                    let t = cx.theme().clone();
                    range
                        .map(|i| {
                            let row = rows[i];
                            let on = selected == Some(row);
                            let base = div()
                                .id(("trow", i))
                                .w_full()
                                .flex()
                                .items_center()
                                .gap(px(7.))
                                .h(px(26.))
                                .mx(px(6.))
                                .pr(px(8.))
                                .rounded(px(5.))
                                .cursor_pointer()
                                .text_size(px(12.5))
                                .when(on, |d| d.bg(t.acw))
                                .when(!on, |d| d.hover(|s| s.bg(t.bg4)))
                                .on_click(cx.listener(move |v, ev: &ClickEvent, window, cx| {
                                    let toggle = v.selected == Some(row) || matches!(row, Row::File(_)) && ev.click_count() == 1 && v.selected != Some(row);
                                    v.selected = Some(row);
                                    window.focus(&v.filter.focus_handle(cx), cx);
                                    match row {
                                        Row::File(fi) if toggle && ev.click_count() == 1 => v.toggle_file(fi, cx),
                                        Row::File(fi) if ev.click_count() >= 2 => v.open_case(fi, None, cx),
                                        Row::Case(fi, ci) if ev.click_count() >= 2 => v.open_case(fi, Some(ci), cx),
                                        _ => {}
                                    }
                                    cx.notify();
                                }));
                            match row {
                                Row::File(fi) => {
                                    let f = &files[fi];
                                    let (dir, name) = f.label.rsplit_once('/').map(|(d, n)| (format!("{d}/"), n.to_string())).unwrap_or((String::new(), f.label.clone()));
                                    base.pl(px(6.))
                                        .child(icon_sized(if f.open { "chevd" } else { "chevr" }, 12., t.tx3))
                                        .child(status_icon(&t, f.status(), 13.))
                                        .child(
                                            div()
                                                .flex()
                                                .flex_1()
                                                .min_w_0()
                                                .overflow_hidden()
                                                .whitespace_nowrap()
                                                .child(div().text_color(t.tx3).child(dir))
                                                .child(div().text_color(t.tx).child(name)),
                                        )
                                        .child(div().flex_none().text_size(px(11.)).text_color(t.tx3).child(match f.time() {
                                            Some(x) => fmt_time(x),
                                            None => f.cases.len().to_string(),
                                        }))
                                }
                                Row::Case(fi, ci) => {
                                    let c = &files[fi].cases[ci];
                                    base.pl(px(38.))
                                        .child(status_icon(&t, c.status, 12.))
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .overflow_hidden()
                                                .whitespace_nowrap()
                                                .text_color(if c.status == Status::Failed { t.err } else { t.tx2 })
                                                .child(c.name.clone()),
                                        )
                                        .when(c.datasets > 0, |d| d.child(div().flex_none().text_size(px(10.5)).text_color(t.tx3).child(format!("×{}", c.datasets))))
                                        .child(div().flex_none().text_size(px(11.)).text_color(t.tx3).child(match (c.status, c.time) {
                                            (Status::Skipped, _) => "skipped".to_string(),
                                            (_, Some(x)) => fmt_time(x),
                                            _ => String::new(),
                                        }))
                                }
                            }
                        })
                        .collect()
                }),
            )
            .track_scroll(&self.scroll)
            .flex_1()
            .into_any_element()
        };
        let progress = if running {
            let done = self.files.iter().flat_map(|f| f.cases.iter()).filter(|c| c.status == Status::Running).count();
            Some(done)
        } else {
            None
        };
        let details = self.details(cx);
        div().flex().size_full().bg(t.bg).child(
            div()
                .flex()
                .flex_col()
                .size_full()
                .child(toolbar)
                .when_some(progress, |d, _| d.child(div().h(px(2.)).w_full().bg(t.ac.opacity(0.6))))
                .child(
                    div()
                        .flex()
                        .flex_1()
                        .min_h_0()
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .flex_none()
                                .w(px(400.))
                                .h_full()
                                .bg(t.bg2)
                                .child(filters)
                                .child(div().flex().flex_col().flex_1().min_h_0().py(px(4.)).child(list))
                                .child(
                                    div()
                                        .id("t-watch")
                                        .flex()
                                        .flex_none()
                                        .items_center()
                                        .gap(px(8.))
                                        .h(px(32.))
                                        .px(px(12.))
                                        .border_t_1()
                                        .border_color(t.line)
                                        .cursor_pointer()
                                        .text_size(px(12.))
                                        .text_color(if watch { t.tx } else { t.tx2 })
                                        .child(checkbox(watch, cx))
                                        .child("Watch mode")
                                        .child(div().text_color(t.tx3).text_size(px(11.5)).child("· reruns on save"))
                                        .child(spacer())
                                        .child(kbd("↵", cx))
                                        .child(div().text_size(px(11.)).text_color(t.tx3).child("run selected"))
                                        .on_click(cx.listener(|v, _: &ClickEvent, _, cx| {
                                            v.watch = !v.watch;
                                            cx.notify();
                                        })),
                                ),
                        )
                        .child(details),
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discovers_pest_and_phpunit() {
        let src = "<?php\nit('adds', function () {\n});\ndescribe('group', function () {\n    it('works inside', function () {\n    });\n});\ntest('plain name', fn () => true);\n";
        let c = discover_file(src, Runner::Pest);
        let names: Vec<&str> = c.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, vec!["it adds", "`group` → it works inside", "plain name"]);
        assert_eq!(c[1].filter, "works inside");
        let src = "<?php\nclass FooTest extends TestCase {\n    public function testOne(): void {}\n    #[Test]\n    public function two(): void {}\n    public function helper() {}\n}\n";
        let c = discover_file(src, Runner::PhpUnit);
        let names: Vec<&str> = c.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, vec!["testOne", "two"]);
        assert_eq!(c[0].line, 2);
    }

    #[test]
    fn applies_junit_results_with_datasets() {
        let root = Path::new("/p");
        let xml = r#"<testsuites><testsuite name="x">
<testcase name="it adds" file="/p/tests/FooTest.php::it adds" time="0.5"/>
<testcase name="it data with data set &quot;(1)&quot;" file="/p/tests/FooTest.php::x" time="0.1"><failure type="E">it data with data set "(1)"Failed asserting.
at /p/tests/FooTest.php:6</failure></testcase>
<testcase name="it data with data set &quot;(2)&quot;" file="/p/tests/FooTest.php::x" time="0.1"/>
<testcase name="it skips" file="/p/tests/FooTest.php::s" time="0"><skipped/></testcase>
</testsuite></testsuites>"#;
        let r = parse_junit(xml, root);
        assert_eq!(r.len(), 4);
        assert_eq!(r[1].message.as_deref(), Some("Failed asserting.\nat /p/tests/FooTest.php:6"));
        let mut files = vec![TestFile {
            path: "/p/tests/FooTest.php".into(),
            rel: "tests/FooTest.php".into(),
            label: "FooTest".into(),
            cases: discover_file("it('adds', fn () => 1);\nit('data', fn ($n) => 1)->with([1, 2]);\n", Runner::Pest),
            open: false,
        }];
        apply_results(&mut files, &r);
        let f = &files[0];
        assert_eq!(f.cases[0].status, Status::Passed);
        assert_eq!(f.cases[1].status, Status::Failed);
        assert_eq!(f.cases[1].datasets, 2);
        assert_eq!(f.cases[2].name, "it skips");
        assert_eq!(f.cases[2].status, Status::Skipped);
        assert_eq!(f.status(), Status::Failed);
        assert_eq!(regex_escape("a (b)."), "a \\(b\\)\\.");
    }
}
