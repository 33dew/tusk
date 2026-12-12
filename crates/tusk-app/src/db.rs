use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

use gpui::{
    App, AppContext, ClickEvent, ClipboardItem, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight, InteractiveElement, IntoElement,
    ParentElement, Render, ScrollHandle, StatefulInteractiveElement, Styled, Subscription, Task, Window, div, prelude::FluentBuilder, px,
};
use serde_json::Value;
use tusk_php::Index;

use crate::actions::RunTinker;
use crate::editor::{Editor, EditorEvent};
use crate::laravel::ToolEvent;
use crate::runtime::{self, Runtime};
use crate::theme::{ActiveTheme, MONO_FONT};
use crate::ui::{ButtonKind, Tone, button, chip, icon_sized, spacer};

pub const RUNNER: &str = include_str!("../../../assets/php/db_runner.php");
const PAGE: usize = 100;

#[derive(Clone, Debug, Default)]
pub struct Grid {
    pub columns: Vec<String>,
    pub types: Vec<String>,
    pub rows: Vec<Vec<Value>>,
    pub total: usize,
    pub ms: f64,
    pub truncated: bool,
    pub affected: Option<u64>,
}

#[derive(Clone, Debug, Default)]
pub struct Info {
    pub driver: String,
    pub database: String,
}

pub fn call(root: &Path, rt: &Runtime, req: &Value) -> Result<Value, String> {
    let out = rt.run_script(root, "db", RUNNER, req.to_string().as_bytes()).map_err(|e| e.to_string())?;
    match out.stdout.rsplit_once("\x1eJSON\n") {
        Some((_, json)) => {
            let v: Value = serde_json::from_str(json.trim()).map_err(|e| format!("Bad response: {e}"))?;
            if v.get("ok").and_then(|o| o.as_bool()) == Some(true) {
                Ok(v)
            } else {
                Err(v.get("error").and_then(|e| e.as_str()).unwrap_or("Query failed").to_string())
            }
        }
        None => {
            let msg = [out.stdout.trim(), out.stderr.trim()].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join("\n");
            Err(if msg.is_empty() { "PHP exited without output".into() } else { msg.lines().take(12).collect::<Vec<_>>().join("\n") })
        }
    }
}

pub fn grid_from(v: &Value) -> Grid {
    let columns: Vec<String> = v.get("columns").and_then(|c| c.as_array()).map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default();
    let schema = v.get("schema").and_then(|s| s.as_array()).cloned().unwrap_or_default();
    let types = columns
        .iter()
        .map(|c| schema.iter().find(|s| s.get("name").and_then(|n| n.as_str()) == Some(c)).and_then(|s| s.get("type")).and_then(|t| t.as_str()).unwrap_or("").to_string())
        .collect();
    Grid {
        columns,
        types,
        rows: v.get("rows").and_then(|r| r.as_array()).map(|a| a.iter().map(|row| row.as_array().cloned().unwrap_or_default()).collect()).unwrap_or_default(),
        total: v.get("total").and_then(|t| t.as_u64()).unwrap_or(0) as usize,
        ms: v.get("ms").and_then(|t| t.as_f64()).unwrap_or(0.),
        truncated: v.get("truncated").and_then(|t| t.as_bool()).unwrap_or(false),
        affected: v.get("affected").and_then(|t| t.as_u64()),
    }
}

pub fn cell_text(v: &Value) -> String {
    match v {
        Value::Null => "NULL".into(),
        Value::String(s) => s.replace('\n', "⏎ "),
        other => other.to_string(),
    }
}

fn col_width(g: &Grid, i: usize) -> f32 {
    let head = g.columns[i].chars().count();
    let body = g.rows.iter().take(60).map(|r| r.get(i).map(|v| cell_text(v).chars().count()).unwrap_or(0)).max().unwrap_or(0);
    (head.max(body) as f32 * 7.4 + 22.).clamp(64., 320.)
}

#[derive(Clone, PartialEq)]
enum Source {
    Table(String),
    Query,
}

pub struct DbView {
    focus: FocusHandle,
    root: PathBuf,
    runtime: Runtime,
    docker: Option<Runtime>,
    info: Option<Info>,
    tables: Vec<String>,
    filter: Entity<Editor>,
    query: Entity<Editor>,
    source: Option<Source>,
    page: usize,
    order: Option<(String, bool)>,
    grid: Option<Grid>,
    cell: Option<(usize, usize)>,
    error: Option<String>,
    loading: bool,
    task: Option<Task<()>>,
    scroll: ScrollHandle,
    _subs: Vec<Subscription>,
}

impl EventEmitter<ToolEvent> for DbView {}

impl Focusable for DbView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl DbView {
    pub fn new(root: PathBuf, index: Arc<RwLock<Index>>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let filter = cx.new(|cx| Editor::single_line("Filter tables", cx));
        let query = cx.new(|cx| {
            let mut e = Editor::open_file(PathBuf::from("query.sql"), "", index, cx);
            e.path = None;
            e
        });
        let subs = vec![cx.subscribe_in(&filter, window, |_, _, ev: &EditorEvent, _, cx| {
            if matches!(ev, EditorEvent::Edited) {
                cx.notify()
            }
        })];
        let (runtime, docker) = runtime::choose(&root, cx);
        let mut v = Self {
            focus: cx.focus_handle(),
            root,
            runtime,
            docker,
            info: None,
            tables: Vec::new(),
            filter,
            query,
            source: None,
            page: 0,
            order: None,
            grid: None,
            cell: None,
            error: None,
            loading: false,
            task: None,
            scroll: ScrollHandle::new(),
            _subs: subs,
        };
        v.load_tables(cx);
        v
    }

    fn request(&mut self, req: Value, cx: &mut Context<Self>, done: impl FnOnce(&mut Self, Value, &mut Context<Self>) + 'static) {
        let (root, rt) = (self.root.clone(), self.runtime.clone());
        self.loading = true;
        self.error = None;
        cx.notify();
        self.task = Some(cx.spawn(async move |this, cx| {
            let res = cx.background_executor().spawn(async move { call(&root, &rt, &req) }).await;
            let _ = this.update(cx, |v, cx| {
                v.loading = false;
                match res {
                    Ok(val) => {
                        if let Some(i) = val.get("info") {
                            v.info = Some(Info {
                                driver: i.get("driver").and_then(|x| x.as_str()).unwrap_or("").into(),
                                database: i.get("database").and_then(|x| x.as_str()).unwrap_or("").into(),
                            });
                        }
                        done(v, val, cx)
                    }
                    Err(e) => v.error = Some(e),
                }
                cx.notify();
            });
        }));
    }

    fn load_tables(&mut self, cx: &mut Context<Self>) {
        self.request(serde_json::json!({"op": "tables"}), cx, |v, val, _| {
            v.tables = val.get("tables").and_then(|t| t.as_array()).map(|a| a.iter().filter_map(|t| t.get("name").and_then(|n| n.as_str()).map(String::from)).collect()).unwrap_or_default();
        });
    }

    pub fn open_table(&mut self, name: String, cx: &mut Context<Self>) {
        if self.source.as_ref() != Some(&Source::Table(name.clone())) {
            self.page = 0;
            self.order = None;
        }
        self.source = Some(Source::Table(name));
        self.reload_page(cx);
    }

    fn reload_page(&mut self, cx: &mut Context<Self>) {
        let Some(Source::Table(name)) = self.source.clone() else { return };
        let mut req = serde_json::json!({"op": "rows", "table": name, "limit": PAGE, "offset": self.page * PAGE});
        if let Some((col, desc)) = &self.order {
            req["order"] = Value::String(col.clone());
            req["desc"] = Value::Bool(*desc);
        }
        self.cell = None;
        self.request(req, cx, |v, val, _| {
            v.grid = Some(grid_from(&val));
            v.scroll.set_offset(gpui::point(px(0.), px(0.)));
        });
    }

    fn run_query(&mut self, cx: &mut Context<Self>) {
        let sql = self.query.read(cx).text().trim().to_string();
        if sql.is_empty() {
            return;
        }
        let destructive = {
            let l = sql.to_ascii_lowercase();
            ["drop ", "truncate ", "delete ", "update ", "alter "].iter().any(|w| l.starts_with(w))
        };
        self.source = Some(Source::Query);
        self.cell = None;
        self.request(serde_json::json!({"op": "query", "sql": sql}), cx, move |v, val, cx| {
            let g = grid_from(&val);
            if let Some(n) = g.affected {
                cx.emit(ToolEvent::Status(format!("{n} row(s) affected")));
                if destructive {
                    v.load_tables(cx);
                }
            }
            v.grid = Some(g);
        });
    }

    fn sort_by(&mut self, col: String, cx: &mut Context<Self>) {
        self.order = match &self.order {
            Some((c, false)) if *c == col => Some((col, true)),
            Some((c, true)) if *c == col => None,
            _ => Some((col, false)),
        };
        self.page = 0;
        self.reload_page(cx);
    }

    fn grid_el(&self, g: &Grid, cx: &mut Context<Self>) -> gpui::AnyElement {
        let t = cx.theme().clone();
        if let Some(n) = g.affected {
            return div().p(px(16.)).text_size(px(13.)).text_color(t.tx2).child(format!("Statement executed · {n} row(s) affected · {} ms", g.ms)).into_any_element();
        }
        if g.columns.is_empty() {
            return div().p(px(16.)).text_size(px(13.)).text_color(t.tx3).child("No rows").into_any_element();
        }
        let widths: Vec<f32> = (0..g.columns.len()).map(|i| col_width(g, i)).collect();
        let total_w: f32 = widths.iter().sum::<f32>() + 48.;
        let is_table = matches!(self.source, Some(Source::Table(_)));
        let mut head = div().flex().h(px(30.)).bg(t.bg2).border_b_1().border_color(t.line).child(div().w(px(48.)).flex_none());
        for (i, c) in g.columns.iter().enumerate() {
            let sorted = self.order.as_ref().filter(|(oc, _)| oc == c).map(|(_, d)| if *d { " ↓" } else { " ↑" }).unwrap_or("");
            let col = c.clone();
            head = head.child(
                div()
                    .id(("db-h", i))
                    .w(px(widths[i]))
                    .flex_none()
                    .flex()
                    .flex_col()
                    .justify_center()
                    .px(px(8.))
                    .border_r_1()
                    .border_color(t.line)
                    .overflow_hidden()
                    .when(is_table, |d| d.cursor_pointer().hover(|s| s.bg(t.bg4)).on_click(cx.listener(move |v, _: &ClickEvent, _, cx| v.sort_by(col.clone(), cx))))
                    .child(div().text_size(px(12.)).font_weight(FontWeight::SEMIBOLD).text_color(t.tx).whitespace_nowrap().child(format!("{c}{sorted}")))
                    .when(!g.types.get(i).is_none_or(|s| s.is_empty()), |d| d.child(div().text_size(px(10.)).text_color(t.tx3).whitespace_nowrap().child(g.types[i].clone()))),
            );
        }
        let mut body = div().flex().flex_col();
        let base = if is_table { self.page * PAGE } else { 0 };
        for (r, row) in g.rows.iter().enumerate() {
            let mut line = div().flex().h(px(26.)).border_b_1().border_color(t.line).hover(|s| s.bg(t.bg2)).child(
                div().w(px(48.)).flex_none().flex().items_center().justify_end().pr(px(8.)).text_size(px(11.)).text_color(t.tx3).font_family(MONO_FONT).child(format!("{}", base + r + 1)),
            );
            for (c, v) in row.iter().enumerate() {
                let on = self.cell == Some((r, c));
                let null = v.is_null();
                line = line.child(
                    div()
                        .id(("db-c", r * 1000 + c))
                        .w(px(*widths.get(c).unwrap_or(&120.)))
                        .flex_none()
                        .flex()
                        .items_center()
                        .px(px(8.))
                        .border_r_1()
                        .border_color(t.line)
                        .overflow_hidden()
                        .cursor_pointer()
                        .when(on, |d| d.bg(t.ac.opacity(0.18)))
                        .on_click(cx.listener(move |v, _: &ClickEvent, _, cx| {
                            v.cell = Some((r, c));
                            cx.notify();
                        }))
                        .child(
                            div()
                                .font_family(MONO_FONT)
                                .text_size(px(12.))
                                .whitespace_nowrap()
                                .text_color(if null { t.tx3 } else if v.is_number() { t.nu } else { t.tx2 })
                                .when(null, |d| d.italic())
                                .child(cell_text(v)),
                        ),
                );
            }
            body = body.child(line);
        }
        div()
            .id("db-grid")
            .flex_1()
            .min_h_0()
            .overflow_scroll()
            .track_scroll(&self.scroll)
            .child(div().w(px(total_w)).flex().flex_col().child(head).child(body))
            .into_any_element()
    }
}

impl Render for DbView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.theme().clone();
        let q = self.filter.read(cx).text().to_ascii_lowercase();
        let header = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.))
            .h(px(44.))
            .px(px(14.))
            .border_b_1()
            .border_color(t.line)
            .child(icon_sized("db", 16., t.ac))
            .child(div().text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).child("Database"))
            .child(
                div()
                    .id("db-runtime")
                    .when(self.docker.is_some(), |d| {
                        d.cursor_pointer().on_click(cx.listener(|v, _: &ClickEvent, _, cx| {
                            v.runtime = runtime::toggle(&v.root, &v.runtime, &v.docker, cx);
                            v.load_tables(cx);
                        }))
                    })
                    .child(chip(self.runtime.label(), if self.runtime == Runtime::Local { Tone::Neutral } else { Tone::Info }, cx)),
            )
            .when_some(self.info.clone(), |d, i| {
                let db = Path::new(&i.database).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or(i.database.clone());
                d.child(div().text_size(px(12.)).text_color(t.tx3).child(format!("{} · {}", i.driver, db)))
            })
            .child(spacer())
            .when(self.loading, |d| d.child(div().text_size(px(12.)).text_color(t.tx3).child("Loading…")))
            .child(button("db-refresh", "Refresh", ButtonKind::Ghost, true, cx).on_click(cx.listener(|v, _: &ClickEvent, _, cx| {
                v.load_tables(cx);
                v.reload_page(cx);
            })));

        let mut list = div().id("db-tables").flex().flex_col().flex_1().min_h_0().overflow_y_scroll().py(px(4.));
        for (i, name) in self.tables.iter().enumerate() {
            if !q.is_empty() && !name.to_ascii_lowercase().contains(&q) {
                continue;
            }
            let on = self.source.as_ref() == Some(&Source::Table(name.clone()));
            let n = name.clone();
            list = list.child(
                div()
                    .id(("db-t", i))
                    .flex()
                    .items_center()
                    .gap(px(7.))
                    .h(px(26.))
                    .px(px(12.))
                    .cursor_pointer()
                    .text_size(px(12.5))
                    .text_color(if on { t.tx } else { t.tx2 })
                    .when(on, |d| d.bg(t.bg4))
                    .hover(|s| s.bg(t.bg3))
                    .on_click(cx.listener(move |v, _: &ClickEvent, _, cx| v.open_table(n.clone(), cx)))
                    .child(icon_sized("list", 13., if on { t.ac } else { t.tx3 }))
                    .child(div().overflow_hidden().whitespace_nowrap().child(name.clone())),
            );
        }
        let sidebar = div()
            .flex()
            .flex_col()
            .w(px(230.))
            .flex_none()
            .border_r_1()
            .border_color(t.line)
            .child(div().p(px(8.)).child(div().h(px(28.)).px(px(8.)).flex().items_center().rounded(px(6.)).bg(t.bg3).border_1().border_color(t.line2).child(self.filter.clone())))
            .child(div().px(px(12.)).pb(px(4.)).text_size(px(11.)).font_weight(FontWeight::SEMIBOLD).text_color(t.tx3).child(format!("TABLES {}", self.tables.len())))
            .child(list);

        let query_bar = div()
            .flex()
            .flex_none()
            .flex_col()
            .border_b_1()
            .border_color(t.line)
            .child(div().h(px(96.)).child(self.query.clone()))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .px(px(10.))
                    .py(px(6.))
                    .bg(t.bg2)
                    .border_t_1()
                    .border_color(t.line)
                    .child(div().text_size(px(11.5)).text_color(t.tx3).child("SQL runs through your Laravel connection"))
                    .child(spacer())
                    .child(button("db-run", "Run  ⌘⏎", ButtonKind::Primary, true, cx).on_click(cx.listener(|v, _: &ClickEvent, _, cx| v.run_query(cx)))),
            );

        let content: gpui::AnyElement = if let Some(e) = &self.error {
            div()
                .m(px(14.))
                .p(px(12.))
                .rounded(px(8.))
                .bg(t.err.opacity(0.1))
                .flex()
                .gap(px(10.))
                .child(icon_sized("err", 15., t.err))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .child(div().font_family(MONO_FONT).text_size(px(12.5)).text_color(t.err).child(e.clone()))
                        .when(self.runtime != Runtime::Local || self.docker.is_some(), |d| {
                            d.child(div().text_size(px(12.)).text_color(t.tx3).child(if self.runtime == Runtime::Local {
                                "Your database host may only be reachable from Docker — click the runtime chip to run through the container."
                            } else {
                                "Is the container running? Start it with `docker compose up -d`, or click the runtime chip to use local PHP."
                            }))
                        }),
                )
                .into_any_element()
        } else if let Some(g) = &self.grid {
            self.grid_el(&g.clone(), cx)
        } else {
            div().p(px(16.)).text_size(px(13.)).text_color(t.tx3).child("Pick a table on the left or run a query.").into_any_element()
        };

        let footer = self.grid.as_ref().filter(|_| self.error.is_none()).map(|g| {
            let is_table = matches!(self.source, Some(Source::Table(_)));
            let pages = g.total.div_ceil(PAGE).max(1);
            let detail = self.cell.and_then(|(r, c)| g.rows.get(r).and_then(|row| row.get(c)).map(|v| (g.columns.get(c).cloned().unwrap_or_default(), v.clone())));
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(10.))
                .h(px(34.))
                .px(px(12.))
                .border_t_1()
                .border_color(t.line)
                .bg(t.bg2)
                .text_size(px(12.))
                .text_color(t.tx3)
                .when(g.affected.is_none(), |d| d.child(format!("{} row(s){} · {} ms", g.total, if g.truncated { ", first 1000 shown" } else { "" }, g.ms)))
                .when_some(detail, |d, (col, v)| {
                    let full = match &v {
                        Value::String(s) => s.clone(),
                        other => other.to_string(),
                    };
                    let copy = full.clone();
                    d.child(div().text_color(t.tx2).child(format!("{col}:")))
                        .child(div().flex_1().min_w_0().font_family(MONO_FONT).text_color(t.tx).overflow_hidden().whitespace_nowrap().child(full))
                        .child(button("db-copy", "Copy", ButtonKind::Ghost, true, cx).on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()));
                            cx.emit(ToolEvent::Status("Copied value".into()));
                        })))
                })
                .child(spacer())
                .when(is_table && pages > 1, |d| {
                    d.child(button("db-prev", "‹", ButtonKind::Ghost, true, cx).on_click(cx.listener(|v, _: &ClickEvent, _, cx| {
                        if v.page > 0 {
                            v.page -= 1;
                            v.reload_page(cx);
                        }
                    })))
                    .child(format!("{} / {}", self.page + 1, pages))
                    .child(button("db-next", "›", ButtonKind::Ghost, true, cx).on_click(cx.listener(move |v, _: &ClickEvent, _, cx| {
                        if v.page + 1 < pages {
                            v.page += 1;
                            v.reload_page(cx);
                        }
                    })))
                })
        });

        div()
            .id("db-view")
            .key_context("Tinker")
            .track_focus(&self.focus)
            .on_action(cx.listener(|v, _: &RunTinker, _, cx| v.run_query(cx)))
            .flex()
            .flex_col()
            .size_full()
            .bg(t.bg)
            .child(header)
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .child(sidebar)
                    .child(div().flex().flex_col().flex_1().min_w_0().child(query_bar).child(content).children(footer)),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_grid_from_response() {
        let v: Value = serde_json::from_str(r#"{"ok":true,"columns":["id","name"],"schema":[{"name":"id","type":"integer"}],"rows":[[1,"A"],[2,null]],"total":2,"ms":0.4}"#).unwrap();
        let g = grid_from(&v);
        assert_eq!(g.columns, vec!["id", "name"]);
        assert_eq!(g.types, vec!["integer", ""]);
        assert_eq!(g.rows.len(), 2);
        assert_eq!(cell_text(&g.rows[1][1]), "NULL");
        assert_eq!(cell_text(&Value::String("a\nb".into())), "a⏎ b");
    }
}
