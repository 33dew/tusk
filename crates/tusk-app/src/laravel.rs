use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, RwLock};
use std::time::Instant;

use gpui::{
    AnyElement, App, AppContext, ClickEvent, ClipboardItem, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight, Hsla,
    InteractiveElement, IntoElement, ParentElement, Render, ScrollStrategy, StatefulInteractiveElement, Styled,
    Subscription, Task, UniformListScrollHandle, Window, div, prelude::FluentBuilder, px, relative, uniform_list,
};
use tusk_php::Index;
use serde_json::Value;

use crate::editor::{Editor, EditorEvent};
use crate::theme::{ActiveTheme, MONO_FONT, Theme};
use crate::ui::{ButtonKind, Tone, button, checkbox, chip, icon_button, icon_sized, kbd, spacer};

pub enum ToolEvent {
    OpenAction { action: String, path: Option<String> },
    OpenFile(PathBuf),
    Run(String),
    Status(String),
    Alert(String),
    Diagnostics(Vec<(PathBuf, Vec<crate::analysis::ExtDiag>)>),
    FilesChanged,
}

pub fn is_laravel(root: &Path) -> bool {
    root.join("artisan").is_file()
}

pub fn artisan(root: &Path, args: &str) -> anyhow::Result<String> {
    let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".into());
    let out = Command::new(shell)
        .arg("-lc")
        .arg(format!("php artisan {args}"))
        .current_dir(root)
        .env("NO_COLOR", "1")
        .stdin(std::process::Stdio::null())
        .output()?;
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        let msg = err.lines().chain(stdout.lines()).map(str::trim).find(|l| !l.is_empty()).unwrap_or("artisan failed").to_string();
        anyhow::bail!(msg);
    }
    Ok(stdout)
}

fn json_slice(s: &str, open: char) -> &str {
    s.find(open).map(|i| &s[i..]).unwrap_or(s)
}

fn method_color(t: &Theme, m: &str) -> Hsla {
    match m {
        "GET" => t.ok,
        "POST" => t.info,
        "PUT" | "PATCH" => t.warn,
        "DELETE" => t.err,
        _ => t.pu,
    }
}

fn method_badge(t: &Theme, m: &str) -> gpui::Div {
    let c = method_color(t, m);
    div()
        .flex_none()
        .w(px(54.))
        .h(px(18.))
        .rounded(px(4.))
        .bg(c.opacity(0.14))
        .text_color(c)
        .text_size(px(10.5))
        .font_weight(FontWeight::BOLD)
        .font_family(MONO_FONT)
        .flex()
        .items_center()
        .justify_center()
        .child(if m == "DELETE" { "DEL".to_string() } else { m.to_string() })
}

fn uri_el(t: &Theme, uri: &str) -> gpui::Div {
    let mut d = div().flex().flex_none().font_family(MONO_FONT).text_size(px(12.)).whitespace_nowrap();
    let s = if uri.starts_with('/') { uri.to_string() } else { format!("/{uri}") };
    let mut rest = s.as_str();
    while let Some(a) = rest.find('{') {
        let b = rest[a..].find('}').map(|b| a + b + 1).unwrap_or(rest.len());
        if a > 0 {
            d = d.child(div().text_color(t.tx).child(rest[..a].to_string()));
        }
        d = d.child(div().text_color(t.pr).child(rest[a..b].to_string()));
        rest = &rest[b..];
    }
    if !rest.is_empty() {
        d = d.child(div().text_color(t.tx).child(rest.to_string()));
    }
    d
}

fn short_middleware(m: &str) -> String {
    let (class, args) = m.split_once(':').map(|(a, b)| (a, Some(b))).unwrap_or((m, None));
    let base = class.rsplit('\\').next().unwrap_or(class);
    let name = match base {
        "Authenticate" => "auth",
        "ThrottleRequests" | "ThrottleRequestsWithRedis" => "throttle",
        "EnsureEmailIsVerified" => "verified",
        "ValidateSignature" => "signed",
        "RequirePassword" => "password.confirm",
        "Authorize" => "can",
        "SubstituteBindings" => "bindings",
        "RedirectIfAuthenticated" => "guest",
        "CheckAbilities" => "abilities",
        "CheckForAnyAbility" => "ability",
        "EnsureFrontendRequestsAreStateful" => "stateful",
        "AuthenticateWithBasicAuth" => "auth.basic",
        "SetCacheHeaders" => "cache.headers",
        other => other,
    };
    match args {
        Some(a) => format!("{name}:{a}"),
        None => name.to_string(),
    }
}

fn short_action(a: &str) -> String {
    a.strip_prefix("App\\Http\\Controllers\\").unwrap_or(a).to_string()
}

fn compact_action(a: &str) -> String {
    let s = short_action(a);
    let parts: Vec<&str> = s.split('\\').collect();
    if parts.len() > 2 { parts[parts.len() - 2..].join("\\") } else { s }
}

#[derive(Clone)]
pub struct Route {
    pub methods: Vec<String>,
    pub uri: String,
    pub name: Option<String>,
    pub action: String,
    pub middleware: Vec<String>,
    pub path: Option<String>,
    pub vendor: bool,
}

impl Route {
    pub fn method(&self) -> String {
        let m: Vec<&String> = self.methods.iter().filter(|m| *m != "HEAD").collect();
        if m.len() > 2 { "ANY".into() } else { m.first().map(|s| s.to_string()).unwrap_or_else(|| "GET".into()) }
    }

    fn class(&self) -> Option<&str> {
        if self.action == "Closure" { None } else { Some(self.action.split('@').next().unwrap_or(&self.action)) }
    }
}

pub fn parse_routes(json: &str) -> anyhow::Result<Vec<Route>> {
    let v: Value = serde_json::from_str(json_slice(json, '['))?;
    let arr = v.as_array().ok_or_else(|| anyhow::anyhow!("unexpected route:list output"))?;
    Ok(arr
        .iter()
        .map(|r| {
            let s = |k: &str| r.get(k).and_then(|x| x.as_str()).map(|x| x.to_string());
            let action = s("action").unwrap_or_else(|| "Closure".into());
            let path = s("path");
            let vendor = match &path {
                Some(p) => p.starts_with("vendor/"),
                None => !action.starts_with("App\\"),
            };
            Route {
                methods: s("method").unwrap_or_default().split('|').map(|x| x.to_string()).collect(),
                uri: s("uri").unwrap_or_default(),
                name: s("name"),
                action,
                middleware: r
                    .get("middleware")
                    .and_then(|m| m.as_array())
                    .map(|a| a.iter().filter_map(|x| x.as_str().map(|x| x.to_string())).collect())
                    .unwrap_or_default(),
                path,
                vendor,
            }
        })
        .collect())
}

const METHODS: [&str; 6] = ["All", "GET", "POST", "PUT", "PATCH", "DELETE"];

pub struct RoutesView {
    focus: FocusHandle,
    root: PathBuf,
    index: Arc<RwLock<Index>>,
    routes: Vec<Route>,
    rows: Vec<usize>,
    filter: Entity<Editor>,
    method: usize,
    vendor: bool,
    selected: Option<usize>,
    loading: bool,
    error: Option<String>,
    loaded_at: Option<Instant>,
    scroll: UniformListScrollHandle,
    _task: Option<Task<()>>,
    _subs: Vec<Subscription>,
}

impl EventEmitter<ToolEvent> for RoutesView {}

impl Focusable for RoutesView {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.filter.focus_handle(cx)
    }
}

impl RoutesView {
    pub fn new(root: PathBuf, index: Arc<RwLock<Index>>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let filter = cx.new(|cx| Editor::single_line("Filter by URI, name or action", cx));
        let subs = vec![cx.subscribe_in(&filter, window, |this, _, ev: &EditorEvent, _, cx| match ev {
            EditorEvent::Edited => this.refilter(cx),
            EditorEvent::Up => this.move_sel(-1, cx),
            EditorEvent::Down => this.move_sel(1, cx),
            EditorEvent::Submit => this.open_selected(cx),
            _ => {}
        })];
        let mut v = Self {
            focus: cx.focus_handle(),
            root,
            index,
            routes: Vec::new(),
            rows: Vec::new(),
            filter,
            method: 0,
            vendor: false,
            selected: None,
            loading: false,
            error: None,
            loaded_at: None,
            scroll: UniformListScrollHandle::new(),
            _task: None,
            _subs: subs,
        };
        v.reload(cx);
        v
    }

    pub fn reload(&mut self, cx: &mut Context<Self>) {
        self.loading = true;
        self.error = None;
        let root = self.root.clone();
        self._task = Some(cx.spawn(async move |this, cx| {
            let res = cx.background_executor().spawn(async move { artisan(&root, "route:list --json").and_then(|s| parse_routes(&s)) }).await;
            let _ = this.update(cx, |v, cx| {
                v.loading = false;
                match res {
                    Ok(r) => {
                        v.routes = r;
                        v.loaded_at = Some(Instant::now());
                    }
                    Err(e) => v.error = Some(e.to_string()),
                }
                v.refilter(cx);
            });
        }));
        cx.notify();
    }

    fn refilter(&mut self, cx: &mut Context<Self>) {
        let q = self.filter.read(cx).text().trim().to_lowercase();
        let method = METHODS[self.method];
        let prev = self.selected;
        self.rows = self
            .routes
            .iter()
            .enumerate()
            .filter(|(_, r)| self.vendor || !r.vendor)
            .filter(|(_, r)| method == "All" || r.methods.iter().any(|m| m == method))
            .filter(|(_, r)| {
                q.is_empty()
                    || q.split_whitespace().all(|w| {
                        r.uri.to_lowercase().contains(w)
                            || r.name.as_deref().unwrap_or("").to_lowercase().contains(w)
                            || r.action.to_lowercase().contains(w)
                    })
            })
            .map(|(i, _)| i)
            .collect();
        if !prev.is_some_and(|p| self.rows.contains(&p)) {
            self.selected = self.rows.first().copied();
        }
        cx.notify();
    }

    fn move_sel(&mut self, d: isize, cx: &mut Context<Self>) {
        if self.rows.is_empty() {
            return;
        }
        let pos = self.selected.and_then(|s| self.rows.iter().position(|r| *r == s)).unwrap_or(0) as isize;
        let next = (pos + d).clamp(0, self.rows.len() as isize - 1) as usize;
        self.selected = Some(self.rows[next]);
        self.scroll.scroll_to_item(next, ScrollStrategy::Nearest);
        cx.notify();
    }

    fn open_selected(&mut self, cx: &mut Context<Self>) {
        if let Some(r) = self.selected.and_then(|i| self.routes.get(i)) {
            cx.emit(ToolEvent::OpenAction { action: r.action.clone(), path: r.path.clone() });
        }
    }

    fn defined_in(&self, r: &Route) -> Option<String> {
        if let Some(p) = &r.path {
            return Some(p.clone());
        }
        let class = r.class()?;
        let idx = self.index.read().ok()?;
        let sym = idx.class(class)?;
        let method = r.action.split_once('@').map(|(_, m)| m).unwrap_or("__invoke");
        let line = idx.member(class, method, &[tusk_php::SymbolKind::Method]).map(|m| m.line).unwrap_or(sym.line);
        let rel = sym.path.strip_prefix(&self.root).map(|p| p.to_string_lossy().to_string()).unwrap_or_else(|_| sym.path.to_string_lossy().to_string());
        Some(format!("{rel}:{}", line + 1))
    }

    fn missing(&self, r: &Route) -> bool {
        let Some(class) = r.class() else { return false };
        let Ok(idx) = self.index.read() else { return false };
        idx.file_count() > 0 && idx.class(class).is_none()
    }

    fn details(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = cx.theme().clone();
        let Some(r) = self.selected.and_then(|i| self.routes.get(i)).cloned() else {
            return div().into_any_element();
        };
        let field = |label: &'static str, value: AnyElement| {
            div()
                .flex()
                .flex_col()
                .gap(px(3.))
                .child(div().text_size(px(11.)).text_color(t.tx3).child(label))
                .child(value)
        };
        let mono = |s: String, c: Hsla| div().font_family(MONO_FONT).text_size(px(12.)).text_color(c).child(s).into_any_element();
        let defined = self.defined_in(&r);
        let missing = self.missing(&r);
        let mut stack = div().flex().flex_col().gap(px(4.));
        for (i, m) in r.middleware.iter().enumerate() {
            stack = stack.child(
                div()
                    .flex()
                    .gap(px(8.))
                    .font_family(MONO_FONT)
                    .text_size(px(11.5))
                    .child(div().w(px(16.)).flex_none().text_color(t.tx3).child(format!("{}", i + 1)))
                    .child(div().min_w_0().overflow_hidden().text_color(t.tx2).child(m.rsplit('\\').next().unwrap_or(m).to_string())),
            );
        }
        let name = r.name.clone();
        let uri = r.uri.clone();
        let action = r.action.clone();
        let path = r.path.clone();
        div()
            .id("route-details")
            .flex()
            .flex_col()
            .flex_none()
            .w(px(290.))
            .h_full()
            .border_l_1()
            .border_color(t.line)
            .bg(t.bg2)
            .overflow_y_scroll()
            .child(div().flex().items_center().h(px(36.)).px(px(14.)).text_size(px(11.)).font_weight(FontWeight::SEMIBOLD).text_color(t.tx2).child("ROUTE DETAILS"))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(14.))
                    .px(px(14.))
                    .pb(px(16.))
                    .child(div().flex().items_center().gap(px(8.)).child(method_badge(&t, &r.method())).child(uri_el(&t, &r.uri)))
                    .child(field("Name", mono(r.name.clone().unwrap_or_else(|| "—".into()), if r.name.is_some() { t.tx } else { t.tx3 })))
                    .child(field(
                        "Action",
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(mono(short_action(&r.action), if missing { t.err } else { t.fn_ }))
                            .when(missing, |d| d.child(chip("missing", Tone::Err, cx)))
                            .into_any_element(),
                    ))
                    .when_some(defined, |d, p| d.child(field("Defined in", mono(p, t.tx2))))
                    .when(!r.methods.is_empty(), |d| d.child(field("Methods", mono(r.methods.join(" | "), t.tx2))))
                    .child(field("Middleware stack", if r.middleware.is_empty() { mono("none".into(), t.tx3) } else { stack.into_any_element() }))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(px(6.))
                            .pt(px(4.))
                            .child(button("rt-open", if action == "Closure" { "Open closure" } else { "Open controller" }, ButtonKind::Primary, true, cx).on_click(
                                cx.listener(move |_, _: &ClickEvent, _, cx| cx.emit(ToolEvent::OpenAction { action: action.clone(), path: path.clone() })),
                            ))
                            .when_some(name, |d, n| {
                                d.child(button("rt-copy", "Copy route()", ButtonKind::Default, true, cx).on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                                    let s = format!("route('{n}')");
                                    cx.write_to_clipboard(ClipboardItem::new_string(s.clone()));
                                    cx.emit(ToolEvent::Status(format!("Copied {s}")));
                                })))
                            })
                            .child(button("rt-uri", "Copy URI", ButtonKind::Default, true, cx).on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                                let s = format!("/{}", uri.trim_start_matches('/'));
                                cx.write_to_clipboard(ClipboardItem::new_string(s.clone()));
                                cx.emit(ToolEvent::Status(format!("Copied {s}")));
                            }))),
                    ),
            )
            .into_any_element()
    }
}

const W_METHOD: f32 = 58.;
const W_URI: f32 = 0.30;
const W_NAME: f32 = 0.20;
const W_ACTION: f32 = 0.30;

impl Render for RoutesView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.theme().clone();
        let total = self.routes.iter().filter(|r| self.vendor || !r.vendor).count();
        let mut methods = div().flex().items_center().gap(px(2.)).p(px(2.)).rounded(px(6.)).bg(t.bg3);
        for (i, m) in METHODS.iter().enumerate() {
            let on = self.method == i;
            methods = methods.child(
                div()
                    .id(("rm", i))
                    .px(px(8.))
                    .h(px(22.))
                    .flex()
                    .items_center()
                    .rounded(px(4.))
                    .text_size(px(11.5))
                    .font_weight(FontWeight::MEDIUM)
                    .cursor_pointer()
                    .text_color(if on { t.tx } else { t.tx3 })
                    .when(on, |d| d.bg(t.bg4))
                    .hover(|s| s.text_color(t.tx))
                    .child(if *m == "DELETE" { "DEL" } else { m })
                    .on_click(cx.listener(move |v, _: &ClickEvent, _, cx| {
                        v.method = i;
                        v.refilter(cx);
                    })),
            );
        }
        let vendor = self.vendor;
        let toolbar = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(10.))
            .h(px(44.))
            .px(px(14.))
            .border_b_1()
            .border_color(t.line)
            .child(icon_sized("route", 16., t.ac))
            .child(div().text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).child("Routes"))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .flex_1()
                    .min_w(px(180.))
                    .max_w(px(360.))
                    .h(px(28.))
                    .px(px(8.))
                    .rounded(px(6.))
                    .bg(t.bg)
                    .border_1()
                    .border_color(t.line2)
                    .child(icon_sized("search", 13., t.tx3))
                    .child(div().flex_1().min_w_0().child(self.filter.clone()))
                    .child(div().text_size(px(11.)).text_color(t.tx3).whitespace_nowrap().child(format!("{} / {}", self.rows.len(), total))),
            )
            .child(methods.flex_none())
            .child(
                div()
                    .id("rt-vendor").flex_none().whitespace_nowrap()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .cursor_pointer()
                    .text_size(px(12.))
                    .text_color(t.tx2)
                    .child(checkbox(vendor, cx))
                    .child("Vendor routes")
                    .on_click(cx.listener(|v, _: &ClickEvent, _, cx| {
                        v.vendor = !v.vendor;
                        v.refilter(cx);
                    })),
            )
            .child(spacer())
            .child(
                div()
                    .text_size(px(11.5))
                    .text_color(t.tx3)
                    .whitespace_nowrap()
                    .child(if self.loading {
                        "Running artisan route:list…".to_string()
                    } else {
                        match self.loaded_at {
                            Some(at) => format!("from artisan · {}", ago(at)),
                            None => String::new(),
                        }
                    }),
            )
            .child(icon_button("rt-refresh", "restart", cx).on_click(cx.listener(|v, _: &ClickEvent, _, cx| v.reload(cx))));
        let head = |label: &'static str, w: Option<f32>| {
            let d = div().text_size(px(11.)).font_weight(FontWeight::SEMIBOLD).text_color(t.tx3).overflow_hidden().whitespace_nowrap().child(label);
            match w {
                Some(w) => d.w(relative(w)).flex_none(),
                None => d.flex_1().min_w_0(),
            }
        };
        let header = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(12.))
            .h(px(30.))
            .px(px(14.))
            .border_b_1()
            .border_color(t.line)
            .bg(t.bg2)
            .child(div().w(px(W_METHOD)).flex_none().text_size(px(11.)).font_weight(FontWeight::SEMIBOLD).text_color(t.tx3).child("METHOD"))
            .child(head("URI", Some(W_URI)))
            .child(head("NAME", Some(W_NAME)))
            .child(head("ACTION", Some(W_ACTION)))
            .child(head("MIDDLEWARE", None));
        let rows = self.rows.clone();
        let routes: Arc<Vec<Route>> = Arc::new(self.routes.clone());
        let selected = self.selected;
        let missing: Vec<bool> = rows.iter().map(|i| self.missing(&self.routes[*i])).collect();
        let body: AnyElement = if let Some(e) = &self.error {
            div()
                .flex()
                .flex_col()
                .flex_1()
                .items_center()
                .justify_center()
                .gap(px(10.))
                .p(px(24.))
                .child(icon_sized("warn", 22., t.err))
                .child(div().text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).child("artisan route:list failed"))
                .child(div().max_w(px(520.)).text_center().font_family(MONO_FONT).text_size(px(12.)).text_color(t.tx2).child(e.clone()))
                .child(button("rt-retry", "Retry", ButtonKind::Default, true, cx).on_click(cx.listener(|v, _: &ClickEvent, _, cx| v.reload(cx))))
                .into_any_element()
        } else if rows.is_empty() {
            div()
                .flex()
                .flex_1()
                .items_center()
                .justify_center()
                .text_color(t.tx3)
                .text_size(px(12.5))
                .child(if self.loading { "Loading routes…" } else { "No routes match" })
                .into_any_element()
        } else {
            uniform_list(
                "routes",
                rows.len(),
                cx.processor(move |_v, range: std::ops::Range<usize>, _window, cx| {
                    let t = cx.theme().clone();
                    range
                        .map(|i| {
                            let ri = rows[i];
                            let r = &routes[ri];
                            let on = selected == Some(ri);
                            let mut mw = div().flex().items_center().gap(px(4.)).flex_1().min_w_0().overflow_hidden();
                            for m in r.middleware.iter().take(4) {
                                mw = mw.child(
                                    div()
                                        .flex_none()
                                        .px(px(5.))
                                        .h(px(17.))
                                        .flex()
                                        .items_center()
                                        .rounded(px(4.))
                                        .bg(t.bg4)
                                        .text_size(px(10.5))
                                        .text_color(t.tx2)
                                        .whitespace_nowrap()
                                        .child(short_middleware(m)),
                                );
                            }
                            let action = if r.action == "Closure" {
                                format!("Closure{}", r.path.as_ref().map(|p| format!(" · {}", p.rsplit('/').next().unwrap_or(p))).unwrap_or_default())
                            } else {
                                compact_action(&r.action)
                            };
                            let miss = missing[i];
                            div()
                                .id(("route", i))
                                .w_full()
                                .flex()
                                .items_center()
                                .gap(px(12.))
                                .h(px(30.))
                                .w_full()
                                .px(px(14.))
                                .border_b_1()
                                .border_color(t.line.opacity(0.5))
                                .cursor_pointer()
                                .when(on, |d| d.bg(t.acw))
                                .when(!on, |d| d.hover(|s| s.bg(t.bg3)))
                                .on_click(cx.listener(move |v, ev: &ClickEvent, window, cx| {
                                    v.selected = Some(ri);
                                    window.focus(&v.filter.focus_handle(cx), cx);
                                    if ev.click_count() >= 2 {
                                        v.open_selected(cx);
                                    }
                                    cx.notify();
                                }))
                                .child(div().w(px(W_METHOD)).flex_none().child(method_badge(&t, &r.method())))
                                .child(div().w(relative(W_URI)).flex_none().overflow_hidden().child(uri_el(&t, &r.uri)))
                                .child(
                                    div()
                                        .w(relative(W_NAME))
                                        .flex_none()
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .font_family(MONO_FONT)
                                        .text_size(px(11.5))
                                        .text_color(if r.name.is_some() { t.tx2 } else { t.tx3 })
                                        .child(r.name.clone().unwrap_or_else(|| "—".into())),
                                )
                                .child(
                                    div()
                                        .w(relative(W_ACTION))
                                        .flex_none()
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .font_family(MONO_FONT)
                                        .text_size(px(11.5))
                                        .text_color(if miss { t.err } else if r.action == "Closure" { t.tx3 } else { t.fn_ })
                                        .child(if miss { format!("{action} ⚠") } else { action }),
                                )
                                .child(mw)
                        })
                        .collect()
                }),
            )
            .track_scroll(&self.scroll)
            .flex_1()
            .into_any_element()
        };
        let details = self.details(cx);
        div()
            .track_focus(&self.focus)
            .flex()
            .size_full()
            .bg(t.bg)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .child(toolbar)
                    .child(header)
                    .child(div().flex().flex_col().flex_1().min_h_0().child(body))
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap(px(6.))
                            .h(px(28.))
                            .px(px(14.))
                            .border_t_1()
                            .border_color(t.line)
                            .text_size(px(11.5))
                            .text_color(t.tx3)
                            .child(kbd("↑↓", cx))
                            .child("select")
                            .child(kbd("↵", cx))
                            .child("open controller · double-click a row · red action = controller class not found in index"),
                    ),
            )
            .child(details)
    }
}

fn ago(at: Instant) -> String {
    let s = at.elapsed().as_secs();
    if s < 60 {
        "just now".into()
    } else if s < 3600 {
        format!("{} min ago", s / 60)
    } else {
        format!("{} h ago", s / 3600)
    }
}

#[derive(Clone)]
pub struct CmdArg {
    pub name: String,
    pub required: bool,
    pub array: bool,
    pub description: String,
    pub default: Option<String>,
}

#[derive(Clone)]
pub struct CmdOpt {
    pub name: String,
    pub shortcut: String,
    pub value: bool,
    pub multiple: bool,
    pub description: String,
    pub default: Option<String>,
}

#[derive(Clone)]
pub struct Cmd {
    pub name: String,
    pub description: String,
    pub args: Vec<CmdArg>,
    pub opts: Vec<CmdOpt>,
}

const GLOBAL_OPTS: [&str; 9] = ["help", "quiet", "verbose", "version", "ansi", "no-ansi", "no-interaction", "env", "silent"];

fn default_str(v: Option<&Value>) -> Option<String> {
    match v? {
        Value::Null | Value::Bool(false) => None,
        Value::String(s) if s.is_empty() => None,
        Value::String(s) => Some(s.clone()),
        Value::Array(a) if a.is_empty() => None,
        Value::Array(a) => Some(a.iter().map(|x| x.as_str().map(|s| s.to_string()).unwrap_or_else(|| x.to_string())).collect::<Vec<_>>().join(", ")),
        other => Some(other.to_string()),
    }
}

pub fn parse_commands(json: &str) -> anyhow::Result<Vec<Cmd>> {
    let v: Value = serde_json::from_str(json_slice(json, '{'))?;
    let cmds = v.get("commands").and_then(|c| c.as_array()).ok_or_else(|| anyhow::anyhow!("unexpected artisan list output"))?;
    let mut out = Vec::new();
    for c in cmds {
        let name = c.get("name").and_then(|x| x.as_str()).unwrap_or_default().to_string();
        if name.is_empty() || name.starts_with('_') || c.get("hidden").and_then(|h| h.as_bool()).unwrap_or(false) {
            continue;
        }
        let def = c.get("definition");
        let args = def
            .and_then(|d| d.get("arguments"))
            .and_then(|a| a.as_object())
            .map(|o| {
                o.values()
                    .map(|a| CmdArg {
                        name: a.get("name").and_then(|x| x.as_str()).unwrap_or_default().to_string(),
                        required: a.get("is_required").and_then(|x| x.as_bool()).unwrap_or(false),
                        array: a.get("is_array").and_then(|x| x.as_bool()).unwrap_or(false),
                        description: a.get("description").and_then(|x| x.as_str()).unwrap_or_default().to_string(),
                        default: default_str(a.get("default")),
                    })
                    .filter(|a| a.name != "command")
                    .collect()
            })
            .unwrap_or_default();
        let opts = def
            .and_then(|d| d.get("options"))
            .and_then(|a| a.as_object())
            .map(|o| {
                o.iter()
                    .filter(|(k, o)| !GLOBAL_OPTS.contains(&k.as_str()) && !o.get("is_hidden").and_then(|x| x.as_bool()).unwrap_or(false))
                    .map(|(k, o)| CmdOpt {
                        name: k.clone(),
                        shortcut: o.get("shortcut").and_then(|x| x.as_str()).unwrap_or_default().to_string(),
                        value: o.get("accept_value").and_then(|x| x.as_bool()).unwrap_or(false),
                        multiple: o.get("is_multiple").and_then(|x| x.as_bool()).unwrap_or(false),
                        description: o.get("description").and_then(|x| x.as_str()).unwrap_or_default().to_string(),
                        default: default_str(o.get("default")),
                    })
                    .collect()
            })
            .unwrap_or_default();
        out.push(Cmd { name, description: c.get("description").and_then(|x| x.as_str()).unwrap_or_default().to_string(), args, opts });
    }
    Ok(out)
}

pub fn project_commands(root: &Path) -> HashMap<String, PathBuf> {
    let re = regex::Regex::new(r#"(?:\$signature\s*=\s*|#\[AsCommand\(\s*(?:name:\s*)?)['"]([A-Za-z0-9:_\-.]+)"#).unwrap();
    let cre = regex::Regex::new(r#"Artisan::command\(\s*['"]([A-Za-z0-9:_\-.]+)"#).unwrap();
    let mut out = HashMap::new();
    let dir = root.join("app/Console/Commands");
    for e in ignore::WalkBuilder::new(&dir).build().flatten() {
        let p = e.path();
        if p.extension().is_some_and(|x| x == "php")
            && let Ok(s) = std::fs::read_to_string(p)
        {
            for c in re.captures_iter(&s) {
                out.insert(c[1].to_string(), p.to_path_buf());
            }
        }
    }
    let console = root.join("routes/console.php");
    if let Ok(s) = std::fs::read_to_string(&console) {
        for c in cre.captures_iter(&s) {
            out.insert(c[1].to_string(), console.clone());
        }
    }
    out
}

pub fn shell_quote(s: &str) -> String {
    if !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || "-_./:=@,+%".contains(c)) {
        s.to_string()
    } else {
        format!("'{}'", s.replace('\'', "'\\''"))
    }
}

#[derive(Clone)]
enum Row {
    Header(String),
    Cmd(usize),
}

enum FieldKind {
    Arg(CmdArg),
    Opt(CmdOpt),
}

struct Field {
    kind: FieldKind,
    input: Option<Entity<Editor>>,
    on: bool,
}

pub struct ArtisanView {
    root: PathBuf,
    commands: Vec<Cmd>,
    project: HashMap<String, PathBuf>,
    recent: Vec<String>,
    rows: Vec<Row>,
    filter: Entity<Editor>,
    selected: Option<usize>,
    fields: Vec<Field>,
    verbosity: usize,
    no_interaction: bool,
    loading: bool,
    error: Option<String>,
    scroll: UniformListScrollHandle,
    _task: Option<Task<()>>,
    _subs: Vec<Subscription>,
    _field_subs: Vec<Subscription>,
}

impl EventEmitter<ToolEvent> for ArtisanView {}

impl Focusable for ArtisanView {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.filter.focus_handle(cx)
    }
}

impl ArtisanView {
    pub fn new(root: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let filter = cx.new(|cx| Editor::single_line("Filter commands", cx));
        let subs = vec![cx.subscribe_in(&filter, window, |this, _, ev: &EditorEvent, window, cx| match ev {
            EditorEvent::Edited => this.refilter(window, cx),
            EditorEvent::Up => this.move_sel(-1, window, cx),
            EditorEvent::Down => this.move_sel(1, window, cx),
            EditorEvent::Submit => this.focus_first_field(window, cx),
            _ => {}
        })];
        let mut v = Self {
            root,
            commands: Vec::new(),
            project: HashMap::new(),
            recent: Vec::new(),
            rows: Vec::new(),
            filter,
            selected: None,
            fields: Vec::new(),
            verbosity: 0,
            no_interaction: false,
            loading: false,
            error: None,
            scroll: UniformListScrollHandle::new(),
            _task: None,
            _subs: subs,
            _field_subs: Vec::new(),
        };
        v.reload(window, cx);
        v
    }

    pub fn reload(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.loading = true;
        self.error = None;
        let root = self.root.clone();
        self._task = Some(cx.spawn_in(window, async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    let cmds = artisan(&root, "list --format=json").and_then(|s| parse_commands(&s));
                    (cmds, project_commands(&root))
                })
                .await;
            let _ = this.update_in(cx, |v, window, cx| {
                v.loading = false;
                v.project = res.1;
                match res.0 {
                    Ok(c) => v.commands = c,
                    Err(e) => v.error = Some(e.to_string()),
                }
                v.refilter(window, cx);
            });
        }));
        cx.notify();
    }

    fn cmd_index(&self, name: &str) -> Option<usize> {
        self.commands.iter().position(|c| c.name == name)
    }

    fn refilter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let q = self.filter.read(cx).text().trim().to_lowercase();
        let matches = |c: &Cmd| q.is_empty() || q.split_whitespace().all(|w| c.name.to_lowercase().contains(w) || c.description.to_lowercase().contains(w));
        let mut rows = Vec::new();
        let mut used = std::collections::HashSet::new();
        let mut project: Vec<usize> = self.commands.iter().enumerate().filter(|(_, c)| self.project.contains_key(&c.name) && matches(c)).map(|(i, _)| i).collect();
        project.sort_by(|a, b| self.commands[*a].name.cmp(&self.commands[*b].name));
        if !project.is_empty() {
            rows.push(Row::Header("Project".into()));
            for i in project {
                used.insert(i);
                rows.push(Row::Cmd(i));
            }
        }
        if q.is_empty() && !self.recent.is_empty() {
            let rec: Vec<usize> = self.recent.iter().filter_map(|n| self.cmd_index(n)).filter(|i| !used.contains(i)).collect();
            if !rec.is_empty() {
                rows.push(Row::Header("Recent".into()));
                rows.extend(rec.into_iter().map(Row::Cmd));
            }
        }
        let mut groups: Vec<(String, Vec<usize>)> = Vec::new();
        for (i, c) in self.commands.iter().enumerate() {
            if used.contains(&i) || !matches(c) {
                continue;
            }
            let ns = c.name.split_once(':').map(|(a, _)| a.to_string()).unwrap_or_else(|| "general".into());
            match groups.iter_mut().find(|g| g.0 == ns) {
                Some(g) => g.1.push(i),
                None => groups.push((ns, vec![i])),
            }
        }
        groups.sort_by(|a, b| (a.0 != "general").cmp(&(b.0 != "general")).then(a.0.cmp(&b.0)));
        for (ns, items) in groups {
            rows.push(Row::Header(ns));
            rows.extend(items.into_iter().map(Row::Cmd));
        }
        self.rows = rows;
        let visible = |s: usize| self.rows.iter().any(|r| matches!(r, Row::Cmd(i) if *i == s));
        if !self.selected.is_some_and(visible) {
            let first = self.rows.iter().find_map(|r| if let Row::Cmd(i) = r { Some(*i) } else { None });
            self.select(first, window, cx);
        }
        cx.notify();
    }

    fn move_sel(&mut self, d: isize, window: &mut Window, cx: &mut Context<Self>) {
        let cmds: Vec<(usize, usize)> = self.rows.iter().enumerate().filter_map(|(ri, r)| if let Row::Cmd(i) = r { Some((ri, *i)) } else { None }).collect();
        if cmds.is_empty() {
            return;
        }
        let pos = self.selected.and_then(|s| cmds.iter().position(|(_, i)| *i == s)).unwrap_or(0) as isize;
        let next = (pos + d).clamp(0, cmds.len() as isize - 1) as usize;
        self.scroll.scroll_to_item(cmds[next].0, ScrollStrategy::Nearest);
        self.select(Some(cmds[next].1), window, cx);
    }

    fn select(&mut self, i: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected == i && !self.fields.is_empty() {
            return;
        }
        self.selected = i;
        self.fields.clear();
        self._field_subs.clear();
        let Some(cmd) = i.and_then(|i| self.commands.get(i)).cloned() else {
            cx.notify();
            return;
        };
        let make_input = |this: &mut Self, placeholder: String, cx: &mut Context<Self>| {
            let ed = cx.new(|cx| Editor::single_line(&placeholder, cx));
            this._field_subs.push(cx.observe(&ed, |_, _, cx| cx.notify()));
            this._field_subs.push(cx.subscribe_in(&ed, window, |this, _, ev: &EditorEvent, _, cx| {
                if let EditorEvent::Submit = ev {
                    this.run(cx);
                }
            }));
            ed
        };
        for a in cmd.args {
            let ph = a.default.clone().unwrap_or_else(|| if a.array { format!("{} …", a.name) } else { a.name.clone() });
            let input = make_input(self, ph, cx);
            self.fields.push(Field { kind: FieldKind::Arg(a), input: Some(input), on: false });
        }
        for o in cmd.opts {
            let input = o.value.then(|| make_input(self, o.default.clone().unwrap_or_default(), cx));
            self.fields.push(Field { kind: FieldKind::Opt(o), input, on: false });
        }
        cx.notify();
    }

    fn focus_first_field(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.fields.iter().find_map(|f| f.input.clone()) {
            Some(ed) => window.focus(&ed.focus_handle(cx), cx),
            None => self.run(cx),
        }
    }

    fn command_line(&self, cx: &App) -> Option<String> {
        let cmd = self.commands.get(self.selected?)?;
        let mut parts = vec!["php".to_string(), "artisan".to_string(), cmd.name.clone()];
        for f in &self.fields {
            let val = f.input.as_ref().map(|e| e.read(cx).text().trim().to_string()).unwrap_or_default();
            match &f.kind {
                FieldKind::Arg(a) => {
                    if a.array {
                        parts.extend(val.split_whitespace().map(shell_quote));
                    } else if !val.is_empty() {
                        parts.push(shell_quote(&val));
                    }
                }
                FieldKind::Opt(o) => {
                    if o.value {
                        if val.is_empty() {
                            continue;
                        }
                        if o.multiple {
                            for v in val.split([',', ' ']).filter(|s| !s.is_empty()) {
                                parts.push(format!("--{}={}", o.name, shell_quote(v)));
                            }
                        } else {
                            parts.push(format!("--{}={}", o.name, shell_quote(&val)));
                        }
                    } else if f.on {
                        parts.push(format!("--{}", o.name));
                    }
                }
            }
        }
        match self.verbosity {
            1 => parts.push("-v".into()),
            2 => parts.push("-vvv".into()),
            3 => parts.push("-q".into()),
            _ => {}
        }
        if self.no_interaction {
            parts.push("--no-interaction".into());
        }
        Some(parts.join(" "))
    }

    fn missing_required(&self, cx: &App) -> Vec<String> {
        self.fields
            .iter()
            .filter_map(|f| match &f.kind {
                FieldKind::Arg(a) if a.required && f.input.as_ref().is_some_and(|e| e.read(cx).text().trim().is_empty()) => Some(a.name.clone()),
                _ => None,
            })
            .collect()
    }

    fn run(&mut self, cx: &mut Context<Self>) {
        let missing = self.missing_required(cx);
        if !missing.is_empty() {
            cx.emit(ToolEvent::Status(format!("Missing required argument: {}", missing.join(", "))));
            return;
        }
        let Some(line) = self.command_line(cx) else { return };
        if let Some(name) = self.selected.and_then(|i| self.commands.get(i)).map(|c| c.name.clone()) {
            self.recent.retain(|n| *n != name);
            self.recent.insert(0, name);
            self.recent.truncate(6);
        }
        cx.emit(ToolEvent::Run(line));
    }

    fn form(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = cx.theme().clone();
        let Some(cmd) = self.selected.and_then(|i| self.commands.get(i)).cloned() else {
            return div()
                .flex()
                .flex_1()
                .items_center()
                .justify_center()
                .text_color(t.tx3)
                .child(if self.loading { "Loading artisan commands…" } else { "Select a command" })
                .into_any_element();
        };
        let source = self.project.get(&cmd.name).cloned();
        let section = |title: &'static str| {
            div().pt(px(6.)).pb(px(2.)).text_size(px(11.)).font_weight(FontWeight::SEMIBOLD).text_color(t.tx3).child(title)
        };
        let input_box = |ed: Entity<Editor>| {
            div()
                .flex()
                .items_center()
                .w(px(260.))
                .flex_none()
                .h(px(28.))
                .px(px(8.))
                .rounded(px(6.))
                .bg(t.bg)
                .border_1()
                .border_color(t.line2)
                .child(div().flex_1().min_w_0().child(ed))
        };
        let mut args = div().flex().flex_col().gap(px(8.));
        let mut opts = div().flex().flex_col().gap(px(8.));
        let mut has_args = false;
        let mut has_opts = false;
        for (fi, f) in self.fields.iter().enumerate() {
            match &f.kind {
                FieldKind::Arg(a) => {
                    has_args = true;
                    args = args.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(14.))
                            .child(
                                div()
                                    .w(px(200.))
                                    .flex_none()
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(6.))
                                            .font_family(MONO_FONT)
                                            .text_size(px(12.5))
                                            .text_color(t.tx)
                                            .child(format!("<{}{}>", a.name, if a.array { "…" } else { "" }))
                                            .when(a.required, |d| d.child(div().text_color(t.err).child("*"))),
                                    )
                                    .child(div().text_size(px(11.)).text_color(t.tx3).child(if a.required { "required" } else { "optional" })),
                            )
                            .when_some(f.input.clone(), |d, ed| d.child(input_box(ed)))
                            .child(div().flex_1().min_w_0().text_size(px(12.)).text_color(t.tx2).child(a.description.clone())),
                    );
                }
                FieldKind::Opt(o) => {
                    has_opts = true;
                    let label = format!("--{}{}", o.name, if o.value { if o.multiple { "=*" } else { "=" } } else { "" });
                    let kind = if o.value {
                        format!("{}{}", if o.multiple { "array" } else { "value" }, o.default.as_ref().map(|d| format!(" · default {d}")).unwrap_or_default())
                    } else {
                        "flag".to_string()
                    };
                    let on = f.on;
                    opts = opts.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(14.))
                            .child(
                                div()
                                    .w(px(200.))
                                    .flex_none()
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(6.))
                                            .font_family(MONO_FONT)
                                            .text_size(px(12.5))
                                            .text_color(t.tx)
                                            .child(label)
                                            .when(!o.shortcut.is_empty(), |d| d.child(div().text_color(t.tx3).text_size(px(11.5)).child(o.shortcut.clone()))),
                                    )
                                    .child(div().text_size(px(11.)).text_color(t.tx3).child(kind)),
                            )
                            .when_some(f.input.clone(), |d, ed| d.child(input_box(ed)))
                            .when(f.input.is_none(), |d| {
                                d.child(
                                    div()
                                        .id(("af", fi))
                                        .w(px(260.))
                                        .flex_none()
                                        .flex()
                                        .items_center()
                                        .gap(px(8.))
                                        .h(px(28.))
                                        .cursor_pointer()
                                        .text_size(px(12.))
                                        .text_color(if on { t.tx } else { t.tx3 })
                                        .child(checkbox(on, cx))
                                        .child(if on { "on" } else { "off" })
                                        .on_click(cx.listener(move |v, _: &ClickEvent, _, cx| {
                                            if let Some(f) = v.fields.get_mut(fi) {
                                                f.on = !f.on;
                                            }
                                            cx.notify();
                                        })),
                                )
                            })
                            .child(div().flex_1().min_w_0().text_size(px(12.)).text_color(t.tx2).child(o.description.clone())),
                    );
                }
            }
        }
        let mut verb = div().flex().items_center().gap(px(2.)).p(px(2.)).rounded(px(6.)).bg(t.bg3);
        for (i, l) in ["normal", "-v", "-vvv", "-q"].iter().enumerate() {
            let on = self.verbosity == i;
            verb = verb.child(
                div()
                    .id(("av", i))
                    .px(px(8.))
                    .h(px(22.))
                    .flex()
                    .items_center()
                    .rounded(px(4.))
                    .font_family(MONO_FONT)
                    .text_size(px(11.5))
                    .cursor_pointer()
                    .text_color(if on { t.tx } else { t.tx3 })
                    .when(on, |d| d.bg(t.bg4))
                    .child(*l)
                    .on_click(cx.listener(move |v, _: &ClickEvent, _, cx| {
                        v.verbosity = i;
                        cx.notify();
                    })),
            );
        }
        let ni = self.no_interaction;
        let line = self.command_line(cx).unwrap_or_default();
        let missing = self.missing_required(cx);
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .child(
                div()
                    .id("artisan-form")
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .gap(px(10.))
                    .px(px(24.))
                    .py(px(18.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .child(div().font_family(MONO_FONT).text_size(px(17.)).font_weight(FontWeight::SEMIBOLD).child(cmd.name.clone()))
                            .when_some(source.clone(), |d, _| d.child(chip("app", Tone::Accent, cx))),
                    )
                    .when_some(source, |d, p| {
                        let rel = p.strip_prefix(&self.root).map(|r| r.to_string_lossy().to_string()).unwrap_or_default();
                        d.child(
                            div()
                                .id("artisan-src")
                                .flex()
                                .items_center()
                                .gap(px(5.))
                                .cursor_pointer()
                                .font_family(MONO_FONT)
                                .text_size(px(11.5))
                                .text_color(t.ac)
                                .hover(|s| s.underline())
                                .child(icon_sized("files", 12., t.ac))
                                .child(rel)
                                .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| cx.emit(ToolEvent::OpenFile(p.clone())))),
                        )
                    })
                    .child(div().text_size(px(13.)).text_color(t.tx2).child(cmd.description.clone()))
                    .when(has_args, |d| d.child(section("ARGUMENTS")).child(args))
                    .when(has_opts, |d| d.child(section("OPTIONS")).child(opts))
                    .child(section("GLOBAL"))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(16.))
                            .child(verb)
                            .child(
                                div()
                                    .id("artisan-ni")
                                    .flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .cursor_pointer()
                                    .text_size(px(12.))
                                    .text_color(t.tx2)
                                    .child(checkbox(ni, cx))
                                    .child(div().font_family(MONO_FONT).child("--no-interaction"))
                                    .on_click(cx.listener(|v, _: &ClickEvent, _, cx| {
                                        v.no_interaction = !v.no_interaction;
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(10.))
                    .px(px(16.))
                    .py(px(12.))
                    .border_t_1()
                    .border_color(t.line)
                    .bg(t.bg2)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .px(px(10.))
                            .py(px(7.))
                            .rounded(px(6.))
                            .bg(t.bg)
                            .border_1()
                            .border_color(t.line2)
                            .font_family(MONO_FONT)
                            .text_size(px(12.))
                            .text_color(t.tx)
                            .overflow_hidden()
                            .child(div().flex().gap(px(6.)).child(div().text_color(t.tx3).flex_none().child("$")).child(line.clone())),
                    )
                    .when(!missing.is_empty(), |d| d.child(div().text_size(px(11.5)).text_color(t.warn).whitespace_nowrap().child(format!("needs <{}>", missing.join("> <")))))
                    .child(button("artisan-copy", "Copy", ButtonKind::Default, false, cx).on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(line.clone()));
                        cx.emit(ToolEvent::Status("Copied command".into()));
                    })))
                    .child(
                        button("artisan-run", "", ButtonKind::Primary, false, cx)
                            .child(icon_sized("play", 13., t.ac_tx))
                            .child("Run")
                            .child(div().text_size(px(11.)).opacity(0.7).child("↵"))
                            .on_click(cx.listener(|v, _: &ClickEvent, _, cx| v.run(cx))),
                    ),
            )
            .into_any_element()
    }
}

impl Render for ArtisanView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.theme().clone();
        let rows = self.rows.clone();
        let cmds: Arc<Vec<String>> = Arc::new(self.commands.iter().map(|c| c.name.clone()).collect());
        let selected = self.selected;
        let list: AnyElement = if let Some(e) = &self.error {
            div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .p(px(14.))
                .child(div().flex().items_center().gap(px(6.)).text_color(t.err).child(icon_sized("warn", 14., t.err)).child("artisan list failed"))
                .child(div().font_family(MONO_FONT).text_size(px(11.5)).text_color(t.tx2).child(e.clone()))
                .into_any_element()
        } else {
            uniform_list(
                "artisan-cmds",
                rows.len(),
                cx.processor(move |_v, range: std::ops::Range<usize>, _window, cx| {
                    let t = cx.theme().clone();
                    range
                        .map(|ri| match &rows[ri] {
                            Row::Header(h) => div()
                                .id(("ah", ri))
                                .w_full()
                                .flex()
                                .items_end()
                                .h(px(28.))
                                .px(px(14.))
                                .pb(px(5.))
                                .text_size(px(10.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(t.tx3)
                                .child(h.to_uppercase()),
                            Row::Cmd(i) => {
                                let i = *i;
                                let on = selected == Some(i);
                                let name = &cmds[i];
                                div()
                                    .id(("ac", ri))
                                    .w_full()
                                    .flex()
                                    .flex_col()
                                    .justify_center()
                                    .h(px(28.))
                                    .mx(px(6.))
                                    .px(px(8.))
                                    .rounded(px(5.))
                                    .cursor_pointer()
                                    .when(on, |d| d.bg(t.acw))
                                    .when(!on, |d| d.hover(|s| s.bg(t.bg4)))
                                    .child(div().font_family(MONO_FONT).text_size(px(12.)).text_color(if on { t.tx } else { t.tx2 }).whitespace_nowrap().child(name.clone()))
                                    .on_click(cx.listener(move |v, _: &ClickEvent, window, cx| {
                                        v.select(Some(i), window, cx);
                                    }))
                            }
                        })
                        .collect()
                }),
            )
            .track_scroll(&self.scroll)
            .flex_1()
            .into_any_element()
        };
        div()
            .flex()
            .size_full()
            .bg(t.bg)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_none()
                    .w(px(280.))
                    .h_full()
                    .border_r_1()
                    .border_color(t.line)
                    .bg(t.bg2)
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap(px(8.))
                            .h(px(44.))
                            .px(px(12.))
                            .border_b_1()
                            .border_color(t.line)
                            .child(icon_sized("zap", 15., t.ac))
                            .child(div().text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).child("Artisan"))
                            .child(div().text_size(px(11.5)).text_color(t.tx3).child(if self.loading { "loading…".to_string() } else { self.commands.len().to_string() }))
                            .child(spacer())
                            .child(icon_button("artisan-refresh", "restart", cx).on_click(cx.listener(|v, _: &ClickEvent, window, cx| v.reload(window, cx)))),
                    )
                    .child(
                        div().flex_none().p(px(8.)).child(
                            div()
                                .flex()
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
                        ),
                    )
                    .child(div().flex().flex_col().flex_1().min_h_0().pb(px(6.)).child(list)),
            )
            .child(self.form(cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_routes_and_commands() {
        let r = parse_routes(r#"[{"domain":null,"method":"GET|HEAD","uri":"api\/v1\/orders\/{order}","name":"orders.show","action":"App\\Http\\Controllers\\OrderController@show","middleware":["api","Illuminate\\Auth\\Middleware\\Authenticate:sanctum"],"path":null}]"#).unwrap();
        assert_eq!(r[0].method(), "GET");
        assert!(!r[0].vendor);
        assert_eq!(short_middleware(&r[0].middleware[1]), "auth:sanctum");
        assert_eq!(short_action(&r[0].action), "OrderController@show");
        let c = parse_commands(r#"{"commands":[{"name":"orders:prune","description":"Prune","definition":{"arguments":[],"options":{"days":{"name":"--days","shortcut":"","accept_value":true,"is_value_required":true,"is_multiple":false,"is_hidden":false,"description":"Days","default":"30"},"help":{"name":"--help","accept_value":false}}}}]}"#).unwrap();
        assert_eq!(c[0].opts.len(), 1);
        assert_eq!(c[0].opts[0].default.as_deref(), Some("30"));
        assert_eq!(shell_quote("it's"), "'it'\\''s'");
        assert_eq!(shell_quote("App\\Models\\User"), "'App\\Models\\User'");
    }
}
