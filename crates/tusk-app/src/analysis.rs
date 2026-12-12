use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Instant;

use gpui::{
    AnyElement, App, AppContext, ClickEvent, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight, InteractiveElement, IntoElement,
    ParentElement, Render, StatefulInteractiveElement, Styled, Subscription, Task, Window, div, prelude::FluentBuilder, px,
};
use tusk_php::Severity;
use regex::Regex;

use crate::editor::{Editor, EditorEvent};
use crate::laravel::{ToolEvent, shell_quote};
use crate::theme::{ActiveTheme, MONO_FONT};
use crate::ui::{ButtonKind, Tone, button, checkbox, chip, icon_sized, spacer};

pub type ExtDiag = (usize, Severity, String);

#[derive(Clone, Debug)]
pub struct Issue {
    pub line: usize,
    pub message: String,
    pub identifier: Option<String>,
    pub tip: Option<String>,
}

#[derive(Clone, Debug)]
pub struct FileIssues {
    pub path: PathBuf,
    pub rel: String,
    pub issues: Vec<Issue>,
}

#[derive(Clone, Debug, Default)]
pub struct StanResult {
    pub files: Vec<FileIssues>,
    pub general: Vec<String>,
}

pub fn parse_phpstan(json: &str, root: &Path) -> anyhow::Result<StanResult> {
    let start = json.find('{').ok_or_else(|| anyhow::anyhow!("PHPStan produced no JSON output"))?;
    let v: serde_json::Value = serde_json::from_str(&json[start..])?;
    let mut out = StanResult::default();
    if let Some(files) = v.get("files").and_then(|f| f.as_object()) {
        for (path, f) in files {
            let issues = f
                .get("messages")
                .and_then(|m| m.as_array())
                .map(|a| {
                    a.iter()
                        .map(|m| Issue {
                            line: m.get("line").and_then(|l| l.as_u64()).unwrap_or(1) as usize,
                            message: m.get("message").and_then(|x| x.as_str()).unwrap_or_default().to_string(),
                            identifier: m.get("identifier").and_then(|x| x.as_str()).map(|s| s.to_string()),
                            tip: m.get("tip").and_then(|x| x.as_str()).map(|s| s.to_string()),
                        })
                        .collect()
                })
                .unwrap_or_default();
            let p = PathBuf::from(path.split(" (in context of").next().unwrap_or(path));
            let rel = p.strip_prefix(root).map(|r| r.to_string_lossy().to_string()).unwrap_or_else(|_| p.to_string_lossy().to_string());
            out.files.push(FileIssues { path: p, rel, issues });
        }
    }
    if let Some(errs) = v.get("errors").and_then(|e| e.as_array()) {
        out.general = errs.iter().filter_map(|e| e.as_str().map(|s| s.to_string())).collect();
    }
    out.files.sort_by(|a, b| a.rel.cmp(&b.rel));
    Ok(out)
}

#[derive(Clone, Debug, PartialEq)]
pub struct PintFile {
    pub path: String,
    pub rules: Vec<String>,
    pub diff: Vec<String>,
    pub include: bool,
}

impl PintFile {
    fn changes(&self) -> usize {
        self.diff.iter().filter(|l| (l.starts_with('+') || l.starts_with('-')) && !l.starts_with("+++") && !l.starts_with("---")).count()
    }
}

pub fn parse_pint(out: &str) -> Vec<PintFile> {
    let mut files: Vec<PintFile> = Vec::new();
    for raw in out.lines() {
        let line = raw.strip_prefix("  ").unwrap_or(raw);
        if let Some(rest) = line.strip_prefix("⨯ ") {
            let rest = rest.trim();
            let (path, rules) = rest.split_once(' ').unwrap_or((rest, ""));
            files.push(PintFile {
                path: path.to_string(),
                rules: rules.split(',').map(|r| r.trim().to_string()).filter(|r| !r.is_empty()).collect(),
                diff: Vec::new(),
                include: true,
            });
        } else if line.starts_with("✓ ") || line.starts_with("──") {
            continue;
        } else if let Some(f) = files.last_mut()
            && (line.starts_with("@@") || line.starts_with('+') || line.starts_with('-') || line.starts_with(' ') || line.is_empty())
        {
            if line.is_empty() && f.diff.is_empty() {
                continue;
            }
            f.diff.push(line.to_string());
        }
    }
    for f in &mut files {
        while f.diff.last().is_some_and(|l| l.trim().is_empty()) {
            f.diff.pop();
        }
    }
    files
}

pub fn stan_config(root: &Path) -> Option<PathBuf> {
    ["phpstan.neon", "phpstan.neon.dist", "phpstan.dist.neon"].iter().map(|n| root.join(n)).find(|p| p.is_file())
}

pub fn read_level(root: &Path) -> Option<String> {
    let s = std::fs::read_to_string(stan_config(root)?).ok()?;
    Regex::new(r"(?m)^\s*level:\s*(\S+)").unwrap().captures(&s).map(|c| c[1].to_string())
}

pub fn write_level(root: &Path, level: &str) -> anyhow::Result<()> {
    let p = stan_config(root).ok_or_else(|| anyhow::anyhow!("no phpstan.neon"))?;
    let s = std::fs::read_to_string(&p)?;
    let re = Regex::new(r"(?m)^(\s*level:\s*)\S+").unwrap();
    if !re.is_match(&s) {
        anyhow::bail!("phpstan.neon has no level: entry");
    }
    std::fs::write(&p, re.replace(&s, |c: &regex::Captures| format!("{}{level}", &c[1])).as_ref())?;
    Ok(())
}

fn baseline_count(root: &Path) -> Option<usize> {
    let s = ["phpstan-baseline.neon", "phpstan-baseline.php"].iter().find_map(|n| std::fs::read_to_string(root.join(n)).ok())?;
    let re = Regex::new(r"(?m)(?:count:\s*|'count'\s*=>\s*)(\d+)").unwrap();
    let n: usize = re.captures_iter(&s).filter_map(|c| c[1].parse::<usize>().ok()).sum();
    Some(if n > 0 { n } else { s.matches("message:").count() })
}

fn shell(root: &Path, cmd: &str) -> std::io::Result<std::process::Output> {
    let sh = std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".into());
    Command::new(sh)
        .arg("-lc")
        .arg(cmd)
        .current_dir(root)
        .env("COLUMNS", "10000")
        .env("NO_COLOR", "1")
        .env_remove("AI_AGENT")
        .env_remove("CLAUDECODE")
        .stdin(Stdio::null())
        .output()
}

const LEVELS: [&str; 12] = ["0", "1", "2", "3", "4", "5", "6", "7", "8", "9", "10", "max"];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Pane {
    Stan,
    Pint,
}

pub struct AnalysisView {
    root: PathBuf,
    pane: Pane,
    has_stan: bool,
    has_pint: bool,
    level: Option<String>,
    baseline: Option<usize>,
    stan: StanResult,
    stan_running: Option<String>,
    stan_error: Option<String>,
    stan_done: Option<(f64, Instant)>,
    stan_ran: bool,
    collapsed: HashSet<String>,
    filter: Entity<Editor>,
    pint: Vec<PintFile>,
    pint_selected: Option<usize>,
    pint_running: Option<&'static str>,
    pint_checked: bool,
    pint_error: Option<String>,
    _stan_task: Option<Task<()>>,
    _pint_task: Option<Task<()>>,
    _subs: Vec<Subscription>,
}

impl EventEmitter<ToolEvent> for AnalysisView {}

impl Focusable for AnalysisView {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.filter.focus_handle(cx)
    }
}

impl AnalysisView {
    pub fn new(root: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let filter = cx.new(|cx| Editor::single_line("Filter by message, identifier or file", cx));
        let subs = vec![cx.subscribe_in(&filter, window, |_, _, ev: &EditorEvent, _, cx| {
            if let EditorEvent::Edited = ev {
                cx.notify();
            }
        })];
        let has_stan = root.join("vendor/bin/phpstan").exists();
        let has_pint = root.join("vendor/bin/pint").exists();
        Self {
            level: read_level(&root),
            baseline: baseline_count(&root),
            pane: if has_stan || !has_pint { Pane::Stan } else { Pane::Pint },
            has_stan,
            has_pint,
            root,
            stan: StanResult::default(),
            stan_running: None,
            stan_error: None,
            stan_done: None,
            stan_ran: false,
            collapsed: HashSet::new(),
            filter,
            pint: Vec::new(),
            pint_selected: None,
            pint_running: None,
            pint_checked: false,
            pint_error: None,
            _stan_task: None,
            _pint_task: None,
            _subs: subs,
        }
    }

    pub fn available(root: &Path) -> bool {
        root.join("vendor/bin/phpstan").exists() || root.join("vendor/bin/pint").exists()
    }

    pub fn run_stan(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        if !self.has_stan || self.stan_running.is_some() {
            return;
        }
        let full = paths.is_empty();
        let rels: Vec<String> = paths.iter().map(|p| p.strip_prefix(&self.root).map(|r| r.to_string_lossy().to_string()).unwrap_or_else(|_| p.to_string_lossy().to_string())).collect();
        self.stan_running = Some(if full { "Running full analysis…".into() } else { format!("Analysing {}…", rels.join(", ")) });
        self.stan_error = None;
        let root = self.root.clone();
        let started = Instant::now();
        let mut cmd = "exec vendor/bin/phpstan analyse --error-format=json --no-progress --no-interaction --memory-limit=2G".to_string();
        for r in &rels {
            cmd.push(' ');
            cmd.push_str(&shell_quote(r));
        }
        self._stan_task = Some(cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    let out = shell(&root, &cmd).map_err(|e| anyhow::anyhow!(e))?;
                    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
                    parse_phpstan(&stdout, &root).map_err(|e| {
                        let err = String::from_utf8_lossy(&out.stderr);
                        let line = err.lines().chain(stdout.lines()).map(str::trim).find(|l| !l.is_empty()).map(|l| l.to_string());
                        anyhow::anyhow!(line.unwrap_or_else(|| e.to_string()))
                    })
                })
                .await;
            let _ = this.update(cx, |v, cx| {
                v.stan_running = None;
                match res {
                    Ok(r) => {
                        let mut updates: Vec<(PathBuf, Vec<ExtDiag>)> = Vec::new();
                        if full {
                            for old in &v.stan.files {
                                if !r.files.iter().any(|f| f.path == old.path) {
                                    updates.push((old.path.clone(), Vec::new()));
                                }
                            }
                            v.stan = r.clone();
                            v.stan_ran = true;
                        } else {
                            for p in &paths {
                                v.stan.files.retain(|f| &f.path != p);
                                if !r.files.iter().any(|f| &f.path == p) {
                                    updates.push((p.clone(), Vec::new()));
                                }
                            }
                            v.stan.files.extend(r.files.iter().cloned());
                            v.stan.files.sort_by(|a, b| a.rel.cmp(&b.rel));
                            v.stan.general = r.general.clone();
                        }
                        for f in &r.files {
                            updates.push((f.path.clone(), f.issues.iter().map(|i| (i.line, Severity::Error, format_issue(i))).collect()));
                        }
                        v.stan_done = Some((started.elapsed().as_secs_f64(), Instant::now()));
                        let total: usize = v.stan.files.iter().map(|f| f.issues.len()).sum();
                        cx.emit(ToolEvent::Diagnostics(updates));
                        if full {
                            if total == 0 {
                                cx.emit(ToolEvent::Status("PHPStan: no errors".into()));
                            } else {
                                cx.emit(ToolEvent::Alert(format!("PHPStan: {total} error{}", if total == 1 { "" } else { "s" })));
                            }
                        }
                    }
                    Err(e) => v.stan_error = Some(e.to_string()),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub fn on_saved(&mut self, path: &Path, cx: &mut Context<Self>) {
        if path.extension().is_none_or(|e| e != "php") {
            return;
        }
        if cx.global::<crate::settings::Settings>().format_on_save && self.has_pint {
            self.format_files(vec![path.to_string_lossy().to_string()], true, cx);
        } else if self.stan_ran {
            self.run_stan(vec![path.to_path_buf()], cx);
        }
    }

    fn set_level(&mut self, level: &str, cx: &mut Context<Self>) {
        match write_level(&self.root, level) {
            Ok(()) => {
                self.level = Some(level.to_string());
                cx.emit(ToolEvent::Status(format!("PHPStan level set to {level} in phpstan.neon")));
                self.run_stan(Vec::new(), cx);
            }
            Err(e) => cx.emit(ToolEvent::Alert(e.to_string())),
        }
        cx.notify();
    }

    fn check_pint(&mut self, cx: &mut Context<Self>) {
        if !self.has_pint || self.pint_running.is_some() {
            return;
        }
        self.pint_running = Some("Checking formatting with Pint…");
        self.pint_error = None;
        let root = self.root.clone();
        self._pint_task = Some(cx.spawn(async move |this, cx| {
            let res = cx.background_executor().spawn(async move { shell(&root, "exec vendor/bin/pint --test -v --no-ansi") }).await;
            let _ = this.update(cx, |v, cx| {
                v.pint_running = None;
                v.pint_checked = true;
                match res {
                    Ok(o) => {
                        let text = String::from_utf8_lossy(&o.stdout).into_owned();
                        v.pint = parse_pint(&text);
                        if v.pint.is_empty() && !o.status.success() {
                            let err = String::from_utf8_lossy(&o.stderr).into_owned() + &text;
                            v.pint_error = err.lines().map(str::trim).find(|l| !l.is_empty()).map(|l| l.to_string());
                        }
                        v.pint_selected = if v.pint.is_empty() { None } else { Some(0) };
                    }
                    Err(e) => v.pint_error = Some(e.to_string()),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn format_files(&mut self, files: Vec<String>, from_save: bool, cx: &mut Context<Self>) {
        if files.is_empty() || self.pint_running.is_some() {
            return;
        }
        self.pint_running = Some("Formatting…");
        let root = self.root.clone();
        let n = files.len();
        let cmd = format!("exec vendor/bin/pint --no-ansi {}", files.iter().map(|f| shell_quote(f)).collect::<Vec<_>>().join(" "));
        let paths: Vec<PathBuf> = files.iter().map(|f| if Path::new(f).is_absolute() { PathBuf::from(f) } else { root.join(f) }).collect();
        self._pint_task = Some(cx.spawn(async move |this, cx| {
            let res = cx.background_executor().spawn(async move { shell(&root, &cmd) }).await;
            let _ = this.update(cx, |v, cx| {
                v.pint_running = None;
                match res {
                    Ok(o) if o.status.success() => {
                        v.pint.retain(|f| !files.contains(&f.path));
                        v.pint_selected = if v.pint.is_empty() { None } else { Some(0) };
                        cx.emit(ToolEvent::FilesChanged);
                        if !from_save {
                            cx.emit(ToolEvent::Status(format!("Pint formatted {n} file{}", if n == 1 { "" } else { "s" })));
                        }
                        if v.stan_ran {
                            v.run_stan(paths, cx);
                        }
                    }
                    Ok(o) => cx.emit(ToolEvent::Alert(String::from_utf8_lossy(&o.stderr).lines().next().unwrap_or("Pint failed").to_string())),
                    Err(e) => cx.emit(ToolEvent::Alert(e.to_string())),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn open(&self, rel: &str, line: usize, cx: &mut Context<Self>) {
        cx.emit(ToolEvent::OpenAction { action: "Closure".into(), path: Some(format!("{rel}:{line}")) });
    }

    fn stan_pane(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = cx.theme().clone();
        if !self.has_stan {
            return div().p(px(24.)).text_size(px(12.5)).text_color(t.tx3).child("PHPStan is not installed (vendor/bin/phpstan). composer require --dev phpstan/phpstan or larastan/larastan.").into_any_element();
        }
        let q = self.filter.read(cx).text().trim().to_lowercase();
        let total: usize = self.stan.files.iter().map(|f| f.issues.len()).sum();
        let lvl = self.level.clone();
        let lvl_idx = lvl.as_deref().and_then(|l| LEVELS.iter().position(|x| *x == l));
        let mut stepper = div().flex().items_center().gap(px(2.)).p(px(2.)).rounded(px(6.)).bg(t.bg3);
        let can_dec = lvl_idx.is_some_and(|i| i > 0);
        let can_inc = lvl_idx.is_some_and(|i| i + 1 < LEVELS.len());
        stepper = stepper
            .child(
                div()
                    .id("lvl-dec")
                    .size(px(22.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(4.))
                    .cursor_pointer()
                    .text_color(if can_dec { t.tx2 } else { t.tx3.opacity(0.4) })
                    .hover(|s| s.bg(t.bg4))
                    .child("−")
                    .on_click(cx.listener(move |v, _: &ClickEvent, _, cx| {
                        if let Some(i) = lvl_idx.filter(|i| *i > 0) {
                            v.set_level(LEVELS[i - 1], cx);
                        }
                    })),
            )
            .child(div().px(px(6.)).text_size(px(12.)).font_weight(FontWeight::MEDIUM).child(format!("Level {}", lvl.clone().unwrap_or_else(|| "?".into()))))
            .child(
                div()
                    .id("lvl-inc")
                    .size(px(22.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(4.))
                    .cursor_pointer()
                    .text_color(if can_inc { t.tx2 } else { t.tx3.opacity(0.4) })
                    .hover(|s| s.bg(t.bg4))
                    .child("+")
                    .on_click(cx.listener(move |v, _: &ClickEvent, _, cx| {
                        if let Some(i) = lvl_idx.filter(|i| i + 1 < LEVELS.len()) {
                            v.set_level(LEVELS[i + 1], cx);
                        }
                    })),
            );
        let toolbar = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(10.))
            .px(px(14.))
            .py(px(8.))
            .border_b_1()
            .border_color(t.line)
            .child(stepper)
            .when_some(self.baseline, |d, b| d.child(chip(format!("{b} in baseline"), Tone::Neutral, cx)))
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
                button("stan-full", "", ButtonKind::Primary, true, cx)
                    .child(icon_sized("play", 12., t.ac_tx))
                    .child("Full analysis")
                    .on_click(cx.listener(|v, _: &ClickEvent, _, cx| v.run_stan(Vec::new(), cx))),
            );
        let status: AnyElement = if let Some(s) = &self.stan_running {
            div().flex().items_center().gap(px(8.)).text_color(t.ac).child(icon_sized("clock", 13., t.ac)).child(s.clone()).into_any_element()
        } else if let Some(e) = &self.stan_error {
            div().flex().items_center().gap(px(8.)).text_color(t.err).child(icon_sized("warn", 13., t.err)).child(format!("PHPStan failed: {e}")).into_any_element()
        } else if let Some((secs, _)) = self.stan_done {
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .text_color(if total == 0 { t.ok } else { t.tx2 })
                .child(icon_sized(if total == 0 { "check" } else { "warn" }, 13., if total == 0 { t.ok } else { t.err }))
                .child(if total == 0 {
                    format!("No errors at level {} · {:.1} s", lvl.clone().unwrap_or_default(), secs)
                } else {
                    format!("{total} errors in {} files · {:.1} s · files re-analyse on save", self.stan.files.iter().filter(|f| !f.issues.is_empty()).count(), secs)
                })
                .into_any_element()
        } else {
            div().text_color(t.tx3).child("Not analysed yet. Full analysis runs PHPStan with your phpstan.neon; afterwards each saved file is re-analysed.").into_any_element()
        };
        let mut list = div().id("stan-list").flex().flex_col().flex_1().min_h_0().overflow_y_scroll().py(px(4.));
        for msg in &self.stan.general {
            list = list.child(div().mx(px(10.)).my(px(4.)).p(px(8.)).rounded(px(6.)).bg(t.errw).text_size(px(12.)).text_color(t.err).child(msg.clone()));
        }
        let mut shown = 0usize;
        for (fi, f) in self.stan.files.iter().enumerate() {
            let issues: Vec<(usize, &Issue)> = f
                .issues
                .iter()
                .enumerate()
                .filter(|(_, i)| q.is_empty() || f.rel.to_lowercase().contains(&q) || i.message.to_lowercase().contains(&q) || i.identifier.as_deref().unwrap_or("").contains(&q))
                .collect();
            if issues.is_empty() {
                continue;
            }
            let name = f.rel.rsplit('/').next().unwrap_or(&f.rel).to_string();
            let dir = f.rel.rsplit_once('/').map(|(d, _)| d.to_string()).unwrap_or_default();
            let open = !self.collapsed.contains(&f.rel);
            let key = f.rel.clone();
            list = list.child(
                div()
                    .id(("sf", fi))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .h(px(28.))
                    .px(px(12.))
                    .cursor_pointer()
                    .hover(|s| s.bg(t.bg3))
                    .text_size(px(12.5))
                    .on_click(cx.listener(move |v, _: &ClickEvent, _, cx| {
                        if !v.collapsed.remove(&key) {
                            v.collapsed.insert(key.clone());
                        }
                        cx.notify();
                    }))
                    .child(icon_sized(if open { "chevd" } else { "chevr" }, 12., t.tx3))
                    .child(icon_sized("files", 14., t.file_color(&name, false)))
                    .child(div().text_color(t.tx).child(name))
                    .child(div().text_color(t.tx3).text_size(px(11.5)).child(dir))
                    .child(chip(issues.len().to_string(), Tone::Err, cx)),
            );
            if !open {
                continue;
            }
            for (ii, i) in issues {
                shown += 1;
                if shown > 3000 {
                    break;
                }
                let rel = f.rel.clone();
                let line = i.line;
                list = list.child(
                    div()
                        .id(("si", fi * 100_000 + ii))
                        .flex()
                        .items_start()
                        .gap(px(8.))
                        .pl(px(40.))
                        .pr(px(12.))
                        .py(px(5.))
                        .cursor_pointer()
                        .hover(|s| s.bg(t.bg3))
                        .on_click(cx.listener(move |v, _: &ClickEvent, _, cx| v.open(&rel, line, cx)))
                        .child(div().pt(px(1.)).child(icon_sized("err", 14., t.err)))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .flex_1()
                                .min_w_0()
                                .gap(px(2.))
                                .child(div().text_size(px(12.5)).text_color(t.tx).child(i.message.clone()))
                                .when_some(i.tip.clone(), |d, tip| d.child(div().text_size(px(11.5)).text_color(t.tx3).child(format!("💡 {tip}")))),
                        )
                        .when_some(i.identifier.clone(), |d, id| d.child(div().flex_none().font_family(MONO_FONT).text_size(px(11.)).text_color(t.tx3).child(id)))
                        .child(div().flex_none().w(px(44.)).flex().justify_end().font_family(MONO_FONT).text_size(px(11.5)).text_color(t.tx3).child(format!(":{}", i.line))),
                );
            }
        }
        if self.stan_ran && total == 0 && self.stan.general.is_empty() {
            list = list.child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(8.))
                    .py(px(48.))
                    .child(icon_sized("check", 26., t.ok))
                    .child(div().text_size(px(14.)).font_weight(FontWeight::SEMIBOLD).child("PHPStan is clean"))
                    .child(div().text_size(px(12.)).text_color(t.tx3).child(format!("Level {} · paths from phpstan.neon", lvl.unwrap_or_default()))),
            );
        }
        div()
            .flex()
            .flex_col()
            .size_full()
            .child(toolbar)
            .child(div().flex().flex_none().items_center().h(px(30.)).px(px(14.)).text_size(px(12.)).border_b_1().border_color(t.line).child(status))
            .child(list)
            .into_any_element()
    }

    fn pint_pane(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = cx.theme().clone();
        if !self.has_pint {
            return div().p(px(24.)).text_size(px(12.5)).text_color(t.tx3).child("Pint is not installed (vendor/bin/pint). composer require --dev laravel/pint.").into_any_element();
        }
        let selected_count = self.pint.iter().filter(|f| f.include).count();
        let fos = cx.global::<crate::settings::Settings>().format_on_save;
        let preset = std::fs::read_to_string(self.root.join("pint.json"))
            .ok()
            .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
            .and_then(|v| v.get("preset").and_then(|p| p.as_str()).map(|p| format!("preset {p} · pint.json")))
            .unwrap_or_else(|| if self.root.join("pint.json").exists() { "pint.json".into() } else { "preset laravel".into() });
        let toolbar = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(10.))
            .px(px(14.))
            .py(px(8.))
            .border_b_1()
            .border_color(t.line)
            .child(div().text_size(px(12.)).text_color(t.tx3).child(preset))
            .child(spacer())
            .child(
                div()
                    .id("pint-fos")
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .cursor_pointer()
                    .text_size(px(12.))
                    .text_color(t.tx2)
                    .child(checkbox(fos, cx))
                    .child("Format on save")
                    .on_click(cx.listener(|_, _: &ClickEvent, _, cx| {
                        let mut s = cx.global::<crate::settings::Settings>().clone();
                        s.format_on_save = !s.format_on_save;
                        cx.set_global(s);
                        cx.notify();
                    })),
            )
            .child(button("pint-check", "Check formatting", ButtonKind::Default, true, cx).on_click(cx.listener(|v, _: &ClickEvent, _, cx| v.check_pint(cx))))
            .when(selected_count > 0, |d| {
                d.child(
                    button("pint-apply", format!("Apply to {selected_count} file{}", if selected_count == 1 { "" } else { "s" }), ButtonKind::Primary, true, cx).on_click(cx.listener(|v, _: &ClickEvent, _, cx| {
                        let files: Vec<String> = v.pint.iter().filter(|f| f.include).map(|f| f.path.clone()).collect();
                        v.format_files(files, false, cx);
                    })),
                )
            });
        let status: Option<String> = self.pint_running.map(|s| s.to_string()).or_else(|| self.pint_error.clone().map(|e| format!("Pint failed: {e}")));
        let body: AnyElement = if !self.pint_checked && self.pint_running.is_none() {
            div().p(px(24.)).text_size(px(12.5)).text_color(t.tx3).child("Check formatting runs pint --test and shows a diff per file before anything is changed.").into_any_element()
        } else if self.pint.is_empty() && self.pint_running.is_none() && self.pint_error.is_none() {
            div()
                .flex()
                .flex_col()
                .items_center()
                .gap(px(8.))
                .py(px(48.))
                .w_full()
                .child(icon_sized("check", 26., t.ok))
                .child(div().text_size(px(14.)).font_weight(FontWeight::SEMIBOLD).child("All files follow the code style"))
                .into_any_element()
        } else {
            let mut files = div().id("pint-files").flex().flex_col().w(px(300.)).flex_none().h_full().border_r_1().border_color(t.line).overflow_y_scroll().py(px(4.));
            let mut rules: HashMap<String, usize> = HashMap::new();
            for (i, f) in self.pint.iter().enumerate() {
                for r in &f.rules {
                    if f.include {
                        *rules.entry(r.clone()).or_default() += 1;
                    }
                }
                let on = self.pint_selected == Some(i);
                let name = f.path.rsplit('/').next().unwrap_or(&f.path).to_string();
                let inc = f.include;
                files = files.child(
                    div()
                        .id(("pf", i))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .h(px(28.))
                        .mx(px(6.))
                        .px(px(8.))
                        .rounded(px(5.))
                        .cursor_pointer()
                        .when(on, |d| d.bg(t.acw))
                        .when(!on, |d| d.hover(|s| s.bg(t.bg4)))
                        .on_click(cx.listener(move |v, _: &ClickEvent, _, cx| {
                            v.pint_selected = Some(i);
                            cx.notify();
                        }))
                        .child(div().id(("pfc", i)).child(checkbox(inc, cx)).on_click(cx.listener(move |v, _: &ClickEvent, _, cx| {
                            cx.stop_propagation();
                            if let Some(f) = v.pint.get_mut(i) {
                                f.include = !f.include;
                            }
                            cx.notify();
                        })))
                        .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_size(px(12.5)).text_color(if inc { t.tx } else { t.tx3 }).child(name))
                        .child(div().text_size(px(11.)).text_color(t.tx3).child(f.changes().to_string())),
                );
            }
            let mut rules: Vec<(String, usize)> = rules.into_iter().collect();
            rules.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
            let rules_el = div()
                .flex()
                .flex_col()
                .gap(px(3.))
                .p(px(12.))
                .border_t_1()
                .border_color(t.line)
                .child(div().text_size(px(11.)).font_weight(FontWeight::SEMIBOLD).text_color(t.tx3).pb(px(4.)).child("RULES IN THIS RUN"))
                .children(rules.into_iter().take(14).map(|(r, n)| {
                    div().flex().gap(px(8.)).font_family(MONO_FONT).text_size(px(11.5)).child(div().flex_1().text_color(t.tx2).child(r)).child(div().text_color(t.tx3).child(n.to_string()))
                }));
            let diff: AnyElement = match self.pint_selected.and_then(|i| self.pint.get(i)) {
                Some(f) => {
                    let rel = f.path.clone();
                    div()
                        .id("pint-diff")
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .overflow_y_scroll()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .h(px(32.))
                                .px(px(12.))
                                .border_b_1()
                                .border_color(t.line)
                                .child(
                                    div()
                                        .id("pint-open")
                                        .font_family(MONO_FONT)
                                        .text_size(px(12.))
                                        .text_color(t.ac)
                                        .cursor_pointer()
                                        .hover(|s| s.underline())
                                        .child(rel.clone())
                                        .on_click(cx.listener(move |v, _: &ClickEvent, _, cx| v.open(&rel, 1, cx))),
                                )
                                .child(spacer())
                                .child(div().text_size(px(11.5)).text_color(t.tx3).child(f.rules.join(", "))),
                        )
                        .child(div().flex().flex_col().py(px(6.)).font_family(MONO_FONT).text_size(px(12.)).line_height(px(18.)).children(f.diff.iter().map(|l| {
                            let (bg, fg) = if l.starts_with("@@") {
                                (t.infow, t.info)
                            } else if l.starts_with('+') {
                                (t.ok.opacity(0.12), t.tx)
                            } else if l.starts_with('-') {
                                (t.err.opacity(0.12), t.tx)
                            } else {
                                (gpui::transparent_black(), t.tx2)
                            };
                            div().px(px(12.)).bg(bg).text_color(fg).whitespace_nowrap().child(if l.is_empty() { " ".to_string() } else { l.clone() })
                        })))
                        .into_any_element()
                }
                None => div().flex_1().into_any_element(),
            };
            div()
                .flex()
                .flex_1()
                .min_h_0()
                .child(div().flex().flex_col().flex_none().h_full().child(files.flex_1()).child(rules_el))
                .child(diff)
                .into_any_element()
        };
        div()
            .flex()
            .flex_col()
            .size_full()
            .child(toolbar)
            .when_some(status, |d, s| d.child(div().flex().flex_none().items_center().h(px(30.)).px(px(14.)).text_size(px(12.)).text_color(t.tx2).border_b_1().border_color(t.line).child(s)))
            .child(body)
            .into_any_element()
    }
}

pub fn format_issue(i: &Issue) -> String {
    match &i.identifier {
        Some(id) => format!("{} [{id}]", i.message),
        None => i.message.clone(),
    }
}

impl Render for AnalysisView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.theme().clone();
        let total: usize = self.stan.files.iter().map(|f| f.issues.len()).sum();
        let tab = |id: &'static str, label: String, on: bool, pane: Pane, cx: &mut Context<Self>| {
            div()
                .id(id)
                .flex()
                .items_center()
                .gap(px(6.))
                .h(px(28.))
                .px(px(10.))
                .rounded(px(6.))
                .cursor_pointer()
                .text_size(px(12.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(if on { t.tx } else { t.tx3 })
                .when(on, |d| d.bg(t.bg4))
                .hover(|s| s.text_color(t.tx))
                .child(label)
                .on_click(cx.listener(move |v, _: &ClickEvent, _, cx| {
                    v.pane = pane;
                    cx.notify();
                }))
        };
        let header = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(6.))
            .h(px(44.))
            .px(px(14.))
            .border_b_1()
            .border_color(t.line)
            .child(icon_sized("shield", 16., t.ac))
            .child(div().text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).mr(px(8.)).child("Code quality"))
            .child(tab("pane-stan", if self.stan_ran || total > 0 { format!("PHPStan {total}") } else { "PHPStan".into() }, self.pane == Pane::Stan, Pane::Stan, cx))
            .child(tab("pane-pint", if self.pint_checked { format!("Pint {}", self.pint.len()) } else { "Pint".into() }, self.pane == Pane::Pint, Pane::Pint, cx));
        let body = match self.pane {
            Pane::Stan => self.stan_pane(cx),
            Pane::Pint => self.pint_pane(cx),
        };
        div().flex().flex_col().size_full().bg(t.bg).child(header).child(div().flex().flex_col().flex_1().min_h_0().child(body))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_phpstan_and_pint() {
        let json = r#"{"totals":{"errors":0,"file_errors":2},"files":{"/p/app/A.php":{"errors":2,"messages":[{"message":"Undefined variable: $x","line":3,"ignorable":true,"identifier":"variable.undefined"},{"message":"Bad","line":9,"ignorable":true,"tip":"Try this"}]}},"errors":["general"]}"#;
        let r = parse_phpstan(json, Path::new("/p")).unwrap();
        assert_eq!(r.files[0].rel, "app/A.php");
        assert_eq!(r.files[0].issues.len(), 2);
        assert_eq!(r.files[0].issues[1].tip.as_deref(), Some("Try this"));
        assert_eq!(r.general, vec!["general"]);
        assert_eq!(format_issue(&r.files[0].issues[0]), "Undefined variable: $x [variable.undefined]");
        let out = "\n  ⨯\n\n  ──── Laravel  \n    FAIL   ..... 1 file, 1 style issue  \n  ⨯ app/bad.php single_quote, braces_position  \n  @@ -1,3 +1,4 @@\n   <?php\n  -echo \"hi\";\n  +echo 'hi';\n\n";
        let p = parse_pint(out);
        assert_eq!(p.len(), 1);
        assert_eq!(p[0].path, "app/bad.php");
        assert_eq!(p[0].rules, vec!["single_quote", "braces_position"]);
        assert_eq!(p[0].diff, vec!["@@ -1,3 +1,4 @@", " <?php", "-echo \"hi\";", "+echo 'hi';"]);
        assert_eq!(p[0].changes(), 2);
    }
}
