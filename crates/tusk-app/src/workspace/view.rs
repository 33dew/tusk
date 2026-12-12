use std::path::PathBuf;

use gpui::{
    AnyElement, ClickEvent, Context, Div, FontWeight, Hsla, InteractiveElement, IntoElement, ModifiersChangedEvent, MouseButton, MouseDownEvent,
    ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder, px, relative,
    uniform_list,
};
use tusk_git::{FileStatus, StatusEntry, relative_time};

use super::{Bottom, SearchRow, Side, Tab, Tool, Workspace};
use crate::actions::*;
use crate::project::project_initials;
use crate::theme::{ActiveTheme, MONO_FONT, Theme, UI_FONT};
use crate::ui::{ButtonKind, Tone, button, checkbox, chip, empty_state, icon_button, icon_sized, kbd, pill, spacer, sym_badge};

fn status_color(t: &Theme, s: FileStatus) -> Hsla {
    match s {
        FileStatus::Modified | FileStatus::Renamed => t.warn,
        FileStatus::Added | FileStatus::Untracked => t.ok,
        FileStatus::Deleted | FileStatus::Conflicted => t.err,
    }
}

fn logo(t: &Theme, size: f32, cut: Hsla) -> Div {
    div()
        .size(px(size))
        .flex_none()
        .rounded_full()
        .bg(t.ac)
        .overflow_hidden()
        .relative()
        .child(div().absolute().top(px(-size * 0.22)).left(px(-size * 0.3)).size(px(size)).rounded_full().bg(cut))
}

fn hash_color(t: &Theme, s: &str) -> Hsla {
    let h = s.bytes().fold(7u32, |a, b| a.wrapping_mul(31).wrapping_add(b as u32));
    [t.ac, t.ok, t.info, t.warn, t.dt, t.ty][(h % 6) as usize]
}

fn tilde(p: &std::path::Path) -> String {
    let s = p.to_string_lossy().to_string();
    match dirs::home_dir().map(|h| h.to_string_lossy().to_string()) {
        Some(h) if s.starts_with(&h) => format!("~{}", &s[h.len()..]),
        _ => s,
    }
}

fn project_badge(t: &Theme, name: &str, size: f32) -> Div {
    let c = hash_color(t, name);
    div()
        .size(px(size))
        .flex_none()
        .rounded(px(size * 0.25))
        .flex()
        .items_center()
        .justify_center()
        .bg(c.opacity(0.85))
        .text_color(gpui::white())
        .text_size(px(size * 0.42))
        .font_weight(FontWeight::BOLD)
        .child(project_initials(name))
}

fn id_hash(p: &std::path::Path) -> usize {
    p.to_string_lossy().bytes().fold(5381usize, |a, b| a.wrapping_mul(33).wrapping_add(b as usize))
}

fn short_type(t: &str) -> String {
    let mut out = String::new();
    let mut word = String::new();
    for ch in t.chars() {
        if ch.is_alphanumeric() || ch == '_' || ch == '\\' {
            word.push(ch);
        } else {
            out.push_str(word.rsplit('\\').next().unwrap_or(""));
            word.clear();
            out.push(ch);
        }
    }
    out.push_str(word.rsplit('\\').next().unwrap_or(""));
    out
}

fn stop_drag(d: gpui::Stateful<Div>) -> gpui::Stateful<Div> {
    d.on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
}

impl Workspace {
    fn titlebar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = cx.theme().clone();
        let has_project = self.root.is_some();
        let branch = self.git.branch.clone();
        let busy = self.git_busy;
        div()
            .id("titlebar")
            .flex()
            .flex_none()
            .items_center()
            .gap(px(6.))
            .h(px(40.))
            .pl(px(80.))
            .pr(px(8.))
            .bg(t.bg2)
            .border_b_1()
            .border_color(t.line)
            .on_mouse_down(MouseButton::Left, |ev, window, _| {
                if ev.click_count == 2 {
                    window.titlebar_double_click();
                } else {
                    window.start_window_move();
                }
            })
            .child(logo(&t, 16., t.bg2))
            .child(div().text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).mr(px(6.)).child("Tusk"))
            .when(has_project, |d| {
                d.child(
                    div()
                        .relative()
                        .child(stop_drag(
                            pill("tb-project", cx)
                                .when(self.project_menu, |d| d.bg(t.bg4).text_color(t.tx))
                                .child(project_badge(&t, &self.name, 18.))
                                .child(self.name.clone())
                                .child(icon_sized("chevd", 14., t.tx3))
                                .on_click(cx.listener(|w, _: &ClickEvent, _, cx| {
                                    w.project_menu = !w.project_menu;
                                    if w.project_menu {
                                        w.jb_recent = crate::project::jetbrains_recent();
                                    }
                                    cx.notify();
                                })),
                        ))
                        .when(self.project_menu, |d| d.child(gpui::deferred(gpui::anchored().child(stop_drag(self.project_menu_el(cx)))).with_priority(2))),
                )
                .when_some(branch, |d, b| {
                    d.child(stop_drag(
                        pill("tb-branch", cx)
                            .child(icon_sized("branch", 14., t.tx2))
                            .child(b)
                            .child(icon_sized("chevd", 14., t.tx3))
                            .on_click(cx.listener(|w, _: &ClickEvent, window, cx| w.open_palette(crate::palette::PaletteMode::Branches, window, cx))),
                    ))
                })
            })
            .child(spacer())
            .when(has_project, |d| {
                d.child(stop_drag(
                    div()
                        .id("omni")
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .w(px(420.))
                        .min_w(px(160.))
                        .flex_shrink_0()
                        .h(px(26.))
                        .pl(px(10.))
                        .pr(px(6.))
                        .rounded(px(7.))
                        .bg(t.bg)
                        .border_1()
                        .border_color(t.line)
                        .text_color(t.tx3)
                        .text_size(px(12.5))
                        .cursor_pointer()
                        .hover(|s| s.border_color(t.line2))
                        .on_click(cx.listener(|w, _: &ClickEvent, window, cx| w.open_palette(crate::palette::PaletteMode::Everywhere, window, cx)))
                        .child(icon_sized("search", 14., t.tx3))
                        .child("Search everywhere")
                        .child(spacer())
                        .child(kbd("⇧⇧", cx)),
                ))
            })
            .child(spacer())
            .when_some(busy, |d, b| d.child(div().text_size(px(12.)).text_color(t.tx3).child(format!("{b}…"))))
            .child(stop_drag(
                icon_button("tb-theme", if t.dark { "sun" } else { "moon" }, cx).on_click(cx.listener(|w, _: &ClickEvent, _, cx| w.toggle_theme(cx))),
            ))
            .when(has_project, |d| {
                d.child(stop_drag(icon_button("tb-panel", "panel", cx).on_click(cx.listener(|w, _: &ClickEvent, window, cx| {
                    w.toggle_bottom(window, cx);
                }))))
            })
    }

    fn project_menu_el(&self, cx: &mut Context<Self>) -> gpui::Stateful<Div> {
        let t = cx.theme().clone();
        let current = self.root.clone();
        let recent: Vec<PathBuf> = cx.global::<crate::project::AppState>().recent.iter().filter(|p| Some(*p) != current.as_ref() && p.is_dir()).cloned().collect();
        let in_recent: Vec<PathBuf> = cx.global::<crate::project::AppState>().recent.clone();
        let item = |id: gpui::ElementId, path: &std::path::Path, active: bool, cx: &mut Context<Self>| {
            let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
            let group: SharedString = format!("pm-{}", path.display()).into();
            let p = path.to_path_buf();
            let p2 = path.to_path_buf();
            let p3 = path.to_path_buf();
            div()
                .id(id.clone())
                .group(group.clone())
                .flex()
                .items_center()
                .gap(px(10.))
                .px(px(8.))
                .py(px(6.))
                .rounded(px(6.))
                .cursor_pointer()
                .hover(|s| s.bg(t.acw))
                .on_click(cx.listener(move |w, ev: &ClickEvent, window, cx| {
                    w.project_menu = false;
                    if w.root.as_ref() != Some(&p) {
                        w.open_project_in(p.clone(), ev.modifiers().platform, window, cx);
                    }
                    cx.notify();
                }))
                .child(project_badge(&t, &name, 24.))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .child(div().text_size(px(13.)).text_color(t.tx).font_weight(if active { FontWeight::SEMIBOLD } else { FontWeight::NORMAL }).child(name))
                        .child(div().text_size(px(11.5)).text_color(t.tx3).overflow_hidden().whitespace_nowrap().child(tilde(path))),
                )
                .when(active, |d| d.child(icon_sized("check", 14., t.ac)))
                .when(!active, |d| {
                    d.child(
                        div()
                            .id(("pm-nw", id_hash(&p3)))
                            .invisible()
                            .group_hover(group.clone(), |s| s.visible())
                            .size(px(20.))
                            .rounded(px(4.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .hover(|s| s.bg(t.bg4))
                            .on_click(cx.listener(move |w, _: &ClickEvent, window, cx| {
                                cx.stop_propagation();
                                w.project_menu = false;
                                w.open_project_in(p3.clone(), true, window, cx);
                                cx.notify();
                            }))
                            .child(icon_sized("maximize", 12., t.tx3)),
                    )
                })
                .when(!active && in_recent.contains(&p2), |d| {
                    d.child(
                        div()
                            .id(("pm-x", id_hash(&p2)))
                            .invisible()
                            .group_hover(group.clone(), |s| s.visible())
                            .size(px(20.))
                            .rounded(px(4.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .hover(|s| s.bg(t.bg4))
                            .on_click(cx.listener(move |w, _: &ClickEvent, _, cx| {
                                cx.stop_propagation();
                                w.forget_recent(&p2, cx);
                            }))
                            .child(icon_sized("x", 12., t.tx3)),
                    )
                })
        };
        let header = |s: &'static str| div().px(px(8.)).pt(px(8.)).pb(px(4.)).text_size(px(11.)).font_weight(FontWeight::SEMIBOLD).text_color(t.tx3).child(s);
        let mut list = div().id("pm-list").flex().flex_col().max_h(px(460.)).overflow_y_scroll();
        if let Some(c) = &current {
            list = list.child(header("Open project")).child(item("pm-current".into(), c, true, cx));
        }
        if !recent.is_empty() {
            list = list.child(header("Recent projects"));
            for (i, p) in recent.iter().enumerate() {
                list = list.child(item(("pm-r", i).into(), p, false, cx));
            }
        }
        let jb: Vec<PathBuf> = self.jb_recent.iter().filter(|p| Some(*p) != current.as_ref() && !recent.contains(p)).cloned().collect();
        if !jb.is_empty() {
            list = list.child(header("From PhpStorm"));
            for (i, p) in jb.iter().enumerate() {
                list = list.child(item(("pm-j", i).into(), p, false, cx));
            }
        }
        div()
            .id("project-menu")
            .occlude()
            .mt(px(30.))
            .w(px(340.))
            .p(px(6.))
            .flex()
            .flex_col()
            .bg(t.bg3)
            .rounded(px(10.))
            .border_1()
            .border_color(t.line2)
            .shadow(t.shadow())
            .on_mouse_down_out(cx.listener(|w, _, _, cx| {
                w.project_menu = false;
                cx.notify();
            }))
            .child(
                div()
                    .id("pm-open")
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .px(px(8.))
                    .h(px(30.))
                    .rounded(px(6.))
                    .cursor_pointer()
                    .text_size(px(13.))
                    .hover(|s| s.bg(t.acw))
                    .child(icon_sized("folder", 15., t.tx2))
                    .child("Open…")
                    .child(spacer())
                    .child(kbd("⌘O", cx))
                    .on_click(cx.listener(|w, _: &ClickEvent, window, cx| {
                        w.project_menu = false;
                        w.prompt_open_folder(window, cx);
                    })),
            )
            .child(
                div()
                    .id("pm-close")
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .px(px(8.))
                    .h(px(30.))
                    .rounded(px(6.))
                    .cursor_pointer()
                    .text_size(px(13.))
                    .hover(|s| s.bg(t.acw))
                    .child(icon_sized("x", 15., t.tx2))
                    .child("Close project")
                    .on_click(cx.listener(|w, _: &ClickEvent, window, cx| {
                        w.project_menu = false;
                        w.close_project(window, cx);
                    })),
            )
            .child(div().my(px(4.)).h(px(1.)).bg(t.line))
            .child(list)
    }

    fn right_rail(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = cx.theme().clone();
        let on = self.right_open;
        div()
            .flex()
            .flex_col()
            .flex_none()
            .items_center()
            .gap(px(2.))
            .w(px(36.))
            .py(px(6.))
            .bg(t.bg2)
            .border_l_1()
            .border_color(t.line)
            .child(
                div()
                    .id("rail-tasks")
                    .group("rtasks")
                    .relative()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(6.))
                    .w(px(28.))
                    .py(px(8.))
                    .rounded(px(7.))
                    .cursor_pointer()
                    .when(on, |d| d.bg(t.acw))
                    .hover(|s| s.bg(t.bg4))
                    .on_click(cx.listener(|w, _: &ClickEvent, window, cx| w.toggle_tasks(window, cx)))
                    .child(icon_sized("play", 16., if on { t.tx } else { t.tx3 }).group_hover("rtasks", |s| s.text_color(t.tx)))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .items_center()
                            .text_size(px(9.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .line_height(px(10.))
                            .text_color(if on { t.tx } else { t.tx3 })
                            .children("TASKS".chars().map(|c| div().child(c.to_string()))),
                    )
                    .when(on, |d| d.child(div().absolute().right(px(-4.)).top(px(8.)).bottom(px(8.)).w(px(2.)).rounded(px(2.)).bg(t.ac))),
            )
    }

    fn rail(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = cx.theme().clone();
        let changes = self.git.change_count();
        let rb = |id: &'static str, ic: &'static str, on: bool, badge: Option<usize>, cx: &mut Context<Self>| {
            let t = cx.theme().clone();
            div()
                .id(id)
                .group("rail")
                .relative()
                .size(px(32.))
                .rounded(px(7.))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .text_color(if on { t.tx } else { t.tx3 })
                .when(on, |d| d.bg(t.acw))
                .hover(|s| s.bg(t.bg4).text_color(t.tx))
                .child(icon_sized(ic, 18., if on { t.tx } else { t.tx3 }).group_hover("rail", |s| s.text_color(t.tx)))
                .when(on, |d| d.child(div().absolute().left(px(-6.)).top(px(8.)).bottom(px(8.)).w(px(2.)).rounded(px(2.)).bg(t.ac)))
                .when_some(badge.filter(|b| *b > 0), |d, b| {
                    d.child(
                        div()
                            .absolute()
                            .top(px(1.))
                            .right(px(1.))
                            .min_w(px(14.))
                            .h(px(14.))
                            .px(px(3.))
                            .rounded(px(7.))
                            .bg(t.ac)
                            .text_color(t.ac_tx)
                            .text_size(px(9.5))
                            .font_weight(FontWeight::BOLD)
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(if b > 99 { "99+".to_string() } else { b.to_string() }),
                    )
                })
        };
        let open = self.side_open;
        let side = self.side;
        let problems = self.bottom == Some(Bottom::Problems);
        let history = self.bottom == Some(Bottom::History);
        let terminal = self.bottom == Some(Bottom::Terminal);
        let tool = self.tool;
        let tests_btn = self.has_tests.then(|| {
            rb("rail-tests", "flask", tool == Some(Tool::Tests), None, cx).on_click(cx.listener(|w, _: &ClickEvent, window, cx| {
                w.toggle_tool(Tool::Tests, window, cx);
            }))
        });
        let quality_btn = self.has_quality.then(|| {
            rb("rail-quality", "shield", tool == Some(Tool::Quality), None, cx).on_click(cx.listener(|w, _: &ClickEvent, window, cx| {
                w.toggle_tool(Tool::Quality, window, cx);
            }))
        });
        let laravel_btns = self.laravel.then(|| {
            div()
                .flex()
                .flex_col()
                .items_center()
                .gap(px(2.))
                .mt(px(4.))
                .pt(px(6.))
                .border_t_1()
                .border_color(t.line)
                .child(rb("rail-routes", "route", tool == Some(Tool::Routes), None, cx).on_click(cx.listener(|w, _: &ClickEvent, window, cx| {
                    w.toggle_tool(Tool::Routes, window, cx);
                })))
                .child(rb("rail-models", "layers", tool == Some(Tool::Models), None, cx).on_click(cx.listener(|w, _: &ClickEvent, window, cx| {
                    w.toggle_tool(Tool::Models, window, cx);
                })))
                .child(rb("rail-artisan", "zap", tool == Some(Tool::Artisan), None, cx).on_click(cx.listener(|w, _: &ClickEvent, window, cx| {
                    w.toggle_tool(Tool::Artisan, window, cx);
                })))
                .child(rb("rail-tinker", "code", tool == Some(Tool::Tinker), None, cx).on_click(cx.listener(|w, _: &ClickEvent, window, cx| {
                    w.toggle_tool(Tool::Tinker, window, cx);
                })))
                .child(rb("rail-db", "db", tool == Some(Tool::Db), None, cx).on_click(cx.listener(|w, _: &ClickEvent, window, cx| {
                    w.toggle_tool(Tool::Db, window, cx);
                })))
                .child(rb("rail-env", "key", tool == Some(Tool::Env), None, cx).on_click(cx.listener(|w, _: &ClickEvent, window, cx| {
                    w.toggle_tool(Tool::Env, window, cx);
                })))
        });
        div()
            .flex()
            .flex_col()
            .flex_none()
            .items_center()
            .gap(px(2.))
            .w(px(44.))
            .py(px(6.))
            .bg(t.bg2)
            .border_r_1()
            .border_color(t.line)
            .child(rb("rail-files", "files", open && side == Side::Explorer, None, cx).on_click(cx.listener(|w, _: &ClickEvent, window, cx| {
                window.dispatch_action(Box::new(ShowExplorer), cx);
                let _ = w;
            })))
            .child(rb("rail-search", "search", open && side == Side::Search, None, cx).on_click(cx.listener(|w, _: &ClickEvent, window, cx| {
                if w.side_open && w.side == Side::Search {
                    w.side_open = false;
                    cx.notify();
                } else {
                    window.dispatch_action(Box::new(ShowSearch), cx);
                }
            })))
            .child(rb("rail-git", "branch", open && side == Side::Git, Some(changes), cx).on_click(cx.listener(|_, _: &ClickEvent, window, cx| {
                window.dispatch_action(Box::new(ShowGit), cx);
            })))
            .children(tests_btn)
            .children(quality_btn)
            .children(laravel_btns)
            .child(rb("rail-debug", "bug", self.bottom == Some(Bottom::Debug), None, cx).on_click(cx.listener(|w, _: &ClickEvent, window, cx| {
                if w.bottom == Some(Bottom::Debug) {
                    w.bottom = None;
                } else if w.debug.is_none() {
                    w.toggle_listening(window, cx);
                } else {
                    w.set_bottom(Some(Bottom::Debug));
                }
                cx.notify();
            })))
            .child(rb("rail-problems", "list", problems, None, cx).on_click(cx.listener(|_, _: &ClickEvent, window, cx| {
                window.dispatch_action(Box::new(ShowProblems), cx);
            })))
            .child(rb("rail-terminal", "terminal", terminal, None, cx).on_click(cx.listener(|w, _: &ClickEvent, window, cx| {
                if w.bottom == Some(Bottom::Terminal) {
                    w.bottom = None;
                    w.focus_active_editor(window, cx);
                    cx.notify();
                } else {
                    w.show_terminal(window, cx);
                }
            })))
            .child(rb("rail-history", "history", history, None, cx).on_click(cx.listener(|w, _: &ClickEvent, _, cx| {
                let next = if w.bottom == Some(Bottom::History) { None } else { Some(Bottom::History) };
                w.set_bottom(next);
                w.refresh_git(cx);
                cx.notify();
            })))
            .child(spacer())
            .child(rb("rail-cmd", "command", false, None, cx).on_click(cx.listener(|w, _: &ClickEvent, window, cx| {
                w.open_palette(crate::palette::PaletteMode::Actions, window, cx);
            })))
    }

    fn panel_handle(&self, side: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = cx.theme().clone();
        let active = self.resizing_panel.map(|(s, _, _)| s == side).unwrap_or(false);
        div()
            .id(if side { "side-resize" } else { "right-resize" })
            .absolute()
            .top_0()
            .bottom_0()
            .when(side, |d| d.right_0())
            .when(!side, |d| d.left_0())
            .w(px(5.))
            .cursor(gpui::CursorStyle::ResizeColumn)
            .when(active, |d| d.bg(t.ac.opacity(0.5)))
            .hover(|s| s.bg(t.ac.opacity(0.35)))
            .on_mouse_down(MouseButton::Left, cx.listener(move |w, ev: &MouseDownEvent, _, cx| {
                let w0 = if side { w.side_w } else { w.right_w };
                w.resizing_panel = Some((side, f32::from(ev.position.x), w0));
                cx.stop_propagation();
                cx.notify();
            }))
            .on_click(cx.listener(move |w, ev: &ClickEvent, _, cx| {
                if ev.click_count() == 2 {
                    if side {
                        w.side_w = 280.;
                    } else {
                        w.right_w = 290.;
                    }
                    let (a, b) = (w.side_w, w.right_w);
                    crate::project::update_state(cx, |s| {
                        s.side_w = Some(a);
                        s.right_w = Some(b);
                    });
                    cx.notify();
                }
            }))
    }

    fn side_header(&self, title: impl Into<SharedString>, cx: &mut Context<Self>) -> Div {
        let t = cx.theme();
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
            .whitespace_nowrap()
            .child(div().flex_1().min_w_0().overflow_hidden().child(title.into().to_uppercase()))
    }

    fn explorer(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = cx.theme().clone();
        let Some(tree) = &self.tree else { return div().into_any_element() };
        let rows = tree.rows.clone();
        let root = tree.root.clone();
        let active = self.active.and_then(|i| self.tabs.get(i)).map(|t| t.path.clone());
        let git = self.git.clone();
        let git_root = self.repo.as_ref().map(|r| r.root().to_path_buf());
        let dirty = self.dirty_paths(cx);
        let count = rows.len();
        let list = uniform_list(
            "tree",
            count,
            cx.processor(move |_w, range: std::ops::Range<usize>, _window, cx| {
                let t = cx.theme().clone();
                range
                    .map(|i| {
                        let r = &rows[i];
                        let on = active.as_ref() == Some(&r.path);
                        let rel = git_root.as_ref().and_then(|g| r.path.strip_prefix(g).ok()).map(|p| p.to_string_lossy().to_string());
                        let st = rel.as_ref().and_then(|rel| {
                            if r.is_dir {
                                let prefix = format!("{rel}/");
                                git.entries.iter().find(|e| e.path.starts_with(&prefix)).map(|_| FileStatus::Modified)
                            } else {
                                git.status_of(rel)
                            }
                        });
                        let name_color = match st {
                            Some(s) => status_color(&t, s),
                            None if r.dim => t.tx3,
                            None => if on { t.tx } else { t.tx2 },
                        };
                        let file_icon_color = if r.is_dir { t.tx3 } else { t.file_color(&r.name, false) };
                        div()
                            .id(i)
                            .w_full()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .h(px(24.))
                            .pl(px(8. + r.depth as f32 * 14.))
                            .pr(px(8.))
                            .text_size(px(13.))
                            .whitespace_nowrap()
                            .cursor_pointer()
                            .when(on, |d| d.bg(t.acw))
                            .hover(|s| s.bg(t.bg4))
                            .on_click(cx.listener(move |w, _: &ClickEvent, window, cx| w.tree_click(i, window, cx)))
                            .on_mouse_down(MouseButton::Right, {
                                let p = r.path.clone();
                                let d = r.is_dir;
                                cx.listener(move |w, ev: &MouseDownEvent, _, cx| {
                                    cx.stop_propagation();
                                    w.open_tree_menu(p.clone(), d, ev.position, cx);
                                })
                            })
                            .on_drag(
                                super::fileops::DraggedPath { path: r.path.clone(), name: r.name.to_string(), is_dir: r.is_dir },
                                |d, _, _, cx| super::fileops::drag_preview(d, cx),
                            )
                            .drag_over::<super::fileops::DraggedPath>({
                                let c = t.acw;
                                let b = t.ac;
                                move |s, _, _, _| s.bg(c).border_1().border_color(b)
                            })
                            .on_drop({
                                let target = r.path.clone();
                                cx.listener(move |w, d: &super::fileops::DraggedPath, _, cx| w.drop_on(d, target.clone(), cx))
                            })
                            .child(if r.is_dir {
                                icon_sized(if r.expanded { "chevd" } else { "chevr" }, 12., t.tx3).into_any_element()
                            } else {
                                div().w(px(12.)).flex_none().into_any_element()
                            })
                            .child(icon_sized(if r.is_dir { "folder" } else { "files" }, 15., file_icon_color))
                            .child(div().min_w_0().overflow_hidden().text_color(name_color).child(r.name.clone()))
                            .when(dirty.contains(&r.path), |d| d.child(div().size(px(6.)).rounded_full().bg(t.tx2).flex_none()))
                            .child(spacer())
                            .when_some(st.filter(|_| !r.is_dir), |d, s| {
                                d.child(div().text_size(px(11.)).font_family(MONO_FONT).text_color(status_color(&t, s)).child(s.letter()))
                            })
                            .into_any_element()
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(&self.tree_scroll)
        .flex_1();
        let name = root.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        div()
            .flex()
            .flex_col()
            .size_full()
            .child(
                self.side_header(name, cx)
                    .child(icon_button("ex-reveal", "target", cx).on_click(cx.listener(|w, _: &ClickEvent, _, cx| w.reveal_active(cx))))
                    .child(icon_button("ex-collapse", "minus", cx).on_click(cx.listener(|w, _: &ClickEvent, _, cx| {
                        if let Some(t) = w.tree.as_mut() {
                            t.collapse_all();
                        }
                        cx.notify();
                    })))
                    .child(icon_button("ex-refresh", "restart", cx).on_click(cx.listener(|w, _: &ClickEvent, _, cx| {
                        if let Some(t) = w.tree.as_mut() {
                            t.invalidate();
                        }
                        w.refresh_git(cx);
                        cx.notify();
                    }))),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .py(px(2.))
                    .on_mouse_down(MouseButton::Right, {
                        let p = root.clone();
                        cx.listener(move |w, ev: &MouseDownEvent, _, cx| w.open_tree_menu(p.clone(), true, ev.position, cx))
                    })
                    .on_drop({
                        let p = root.clone();
                        cx.listener(move |w, d: &super::fileops::DraggedPath, _, cx| w.drop_on(d, p.clone(), cx))
                    })
                    .child(list),
            )
            .child(self.structure(cx))
            .text_color(t.tx2)
            .into_any_element()
    }

    fn structure(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = cx.theme().clone();
        let Some(tab) = self.active.and_then(|i| self.tabs.get(i)) else { return div().into_any_element() };
        let Some(path) = tab.editor.read(cx).path.clone() else { return div().into_any_element() };
        let syms: Vec<tusk_php::Symbol> = self
            .index
            .read()
            .ok()
            .map(|g| g.file_symbols(&path).iter().filter(|s| !matches!(s.kind, tusk_php::SymbolKind::EnumCase)).cloned().collect())
            .unwrap_or_default();
        if syms.is_empty() {
            return div().into_any_element();
        }
        let ed = tab.editor.clone();
        let cur = tab.editor.read(cx).selection().head;
        let rows: Vec<AnyElement> = syms
            .iter()
            .take(60)
            .enumerate()
            .map(|(i, s)| {
                let color = if s.kind.is_class_like() {
                    t.ty
                } else {
                    match s.kind {
                        tusk_php::SymbolKind::Method | tusk_php::SymbolKind::Function => t.fn_,
                        tusk_php::SymbolKind::Property => t.va,
                        _ => t.nu,
                    }
                };
                let on = s.full_range.contains(&cur) && !s.kind.is_class_like();
                let range = s.range.clone();
                let ed = ed.clone();
                div()
                    .id(("sym", i))
                    .flex()
                    .items_center()
                    .gap(px(7.))
                    .h(px(22.))
                    .pl(px(if s.kind.is_class_like() { 12. } else { 26. }))
                    .pr(px(8.))
                    .text_size(px(12.5))
                    .whitespace_nowrap()
                    .cursor_pointer()
                    .when(on, |d| d.bg(t.acw))
                    .hover(|st| st.bg(t.bg4))
                    .on_click(move |_, window, cx| {
                        ed.update(cx, |e, cx| e.select_range(range.start..range.start, cx));
                        let f = ed.read(cx).focus.clone();
                        window.focus(&f, cx);
                    })
                    .child(sym_badge(s.kind.letter(), color))
                    .child(div().text_color(t.tx).child(s.name.clone()))
                    .child(div().min_w_0().overflow_hidden().text_color(t.tx3).font_family(MONO_FONT).text_size(px(11.5)).child(s.type_hint.as_deref().map(short_type).unwrap_or_default()))
                    .into_any_element()
            })
            .collect();
        div()
            .flex_none()
            .flex()
            .flex_col()
            .max_h(px(240.))
            .border_t_1()
            .border_color(t.line)
            .child(self.side_header("Structure", cx))
            .child(div().id("structure").flex().flex_col().overflow_y_scroll().pb(px(4.)).children(rows))
            .into_any_element()
    }

    fn input_box(&self, input: AnyElement, cx: &mut Context<Self>) -> Div {
        let t = cx.theme();
        div().flex().items_center().gap(px(8.)).min_h(px(30.)).px(px(8.)).py(px(4.)).rounded(px(6.)).bg(t.bg).border_1().border_color(t.line2).child(input)
    }

    fn search_panel(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = cx.theme().clone();
        let rows = self.search_rows.clone();
        let hits = self.search_hits.clone();
        let count = rows.len();
        let files = rows.iter().filter(|r| matches!(r, SearchRow::File { .. })).count();
        let summary = if self.search_running {
            "Searching…".to_string()
        } else if hits.is_empty() {
            if self.search_input.read(cx).text().trim().len() >= 2 { "No results".into() } else { String::new() }
        } else {
            format!("{}{} results in {} files", hits.len(), if self.search_truncated { "+" } else { "" }, files)
        };
        let list = uniform_list(
            "search-results",
            count,
            cx.processor(move |_w, range: std::ops::Range<usize>, _window, cx| {
                let t = cx.theme().clone();
                range
                    .map(|i| match &rows[i] {
                        SearchRow::File { rel, count } => {
                            let (dir, name) = match rel.rfind('/') {
                                Some(p) => (rel[..p].to_string(), rel[p + 1..].to_string()),
                                None => (String::new(), rel.clone()),
                            };
                            div()
                                .id(i)
                                .w_full()
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .h(px(24.))
                                .px(px(10.))
                                .text_size(px(12.5))
                                .whitespace_nowrap()
                                .child(icon_sized("files", 14., t.file_color(&name, false)))
                                .child(div().text_color(t.tx).child(name.clone()))
                                .child(div().min_w_0().overflow_hidden().text_color(t.tx3).text_size(px(11.5)).child(dir))
                                .child(spacer())
                                .child(chip(count.to_string(), Tone::Neutral, cx))
                                .into_any_element()
                        }
                        SearchRow::Hit(h) => {
                            let hit = &hits[*h];
                            let pre = hit.text[..hit.hit.start].to_string();
                            let mid = hit.text[hit.hit.clone()].to_string();
                            let post = hit.text[hit.hit.end..].to_string();
                            let hi = *h;
                            div()
                                .id(i)
                                .w_full()
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .h(px(22.))
                                .pl(px(30.))
                                .pr(px(8.))
                                .text_size(px(12.))
                                .font_family(MONO_FONT)
                                .whitespace_nowrap()
                                .overflow_hidden()
                                .cursor_pointer()
                                .hover(|s| s.bg(t.bg4))
                                .on_click(cx.listener(move |w, _: &ClickEvent, window, cx| w.open_search_hit(hi, window, cx)))
                                .child(div().w(px(30.)).flex_none().text_color(t.tx3).text_size(px(11.)).child((hit.line + 1).to_string()))
                                .child(
                                    div()
                                        .flex()
                                        .min_w_0()
                                        .overflow_hidden()
                                        .text_color(t.tx2)
                                        .child(pre)
                                        .child(div().bg(t.warnw).text_color(t.tx).rounded(px(2.)).child(mid))
                                        .child(post),
                                )
                                .into_any_element()
                        }
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(&self.search_scroll)
        .flex_1();
        let input = self.search_input.clone().into_any_element();
        div()
            .flex()
            .flex_col()
            .size_full()
            .child(self.side_header("Search", cx))
            .child(
                div()
                    .px(px(10.))
                    .pb(px(8.))
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(self.input_box(div().flex().items_center().gap(px(8.)).w_full().child(icon_sized("search", 14., t.tx3)).child(div().flex_1().child(input)).into_any_element(), cx))
                    .child(div().text_size(px(11.5)).text_color(t.tx3).child(summary)),
            )
            .child(div().flex().flex_col().flex_1().min_h_0().child(list))
            .into_any_element()
    }

    fn git_row(&self, id: (&'static str, usize), e: &StatusEntry, staged: bool, cx: &mut Context<Self>) -> AnyElement {
        let t = cx.theme().clone();
        let st = if staged { e.staged } else { e.unstaged }.unwrap_or(FileStatus::Modified);
        let (dir, name) = match e.path.rfind('/') {
            Some(p) => (e.path[..p].to_string(), e.path[p + 1..].to_string()),
            None => (String::new(), e.path.clone()),
        };
        let rel = e.path.clone();
        let rel2 = rel.clone();
        let rel3 = rel.clone();
        let abs: Option<PathBuf> = self.repo.as_ref().map(|r| r.root().join(&rel));
        let deleted = st == FileStatus::Deleted;
        let group: SharedString = format!("gitrow-{}-{}", id.0, id.1).into();
        div()
            .id(id)
            .group(group.clone())
            .flex()
            .items_center()
            .gap(px(7.))
            .h(px(26.))
            .pl(px(12.))
            .pr(px(8.))
            .text_size(px(12.5))
            .whitespace_nowrap()
            .cursor_pointer()
            .hover(|s| s.bg(t.bg4))
            .on_click(cx.listener(move |w, _: &ClickEvent, window, cx| {
                if let Some(p) = abs.clone().filter(|_| !deleted) {
                    w.open_file(p, true, window, cx);
                }
            }))
            .child(icon_sized("files", 14., t.file_color(&name, false)))
            .child(div().text_color(if deleted { t.tx3 } else { t.tx }).child(name))
            .child(div().min_w_0().overflow_hidden().text_color(t.tx3).text_size(px(11.5)).child(dir))
            .child(spacer())
            .child(
                div()
                    .flex()
                    .gap(px(2.))
                    .invisible()
                    .group_hover(group, |s| s.visible())
                    .when(!staged, |d| {
                        d.child(icon_button(("git-discard", id.1 + if id.0 == "u" { 0 } else { 100_000 }), "undo", cx).on_click(cx.listener(move |w, _: &ClickEvent, _, cx| {
                            cx.stop_propagation();
                            w.discard(rel3.clone(), cx);
                        })))
                    })
                    .child(icon_button(("git-stage", id.1 + if id.0 == "s" { 200_000 } else { 300_000 }), if staged { "minus" } else { "plus" }, cx).on_click(cx.listener(
                        move |w, _: &ClickEvent, _, cx| {
                            cx.stop_propagation();
                            w.stage(vec![rel2.clone()], !staged, cx);
                        },
                    ))),
            )
            .child(div().w(px(14.)).text_center().font_family(MONO_FONT).text_size(px(11.)).font_weight(FontWeight::BOLD).text_color(status_color(&t, st)).child(st.letter()))
            .into_any_element()
    }

    fn git_panel(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = cx.theme().clone();
        if self.repo.is_none() {
            return div()
                .flex()
                .flex_col()
                .size_full()
                .child(self.side_header("Git", cx))
                .child(empty_state("branch", "Not a Git repository", "This folder isn’t tracked by Git yet. Run git init in a terminal to start.", cx))
                .into_any_element();
        }
        let staged: Vec<StatusEntry> = self.git.staged().cloned().collect();
        let unstaged: Vec<StatusEntry> = self.git.unstaged().cloned().collect();
        let untracked: Vec<StatusEntry> = self.git.untracked().cloned().collect();
        let n_commit = if staged.is_empty() { self.git.change_count() } else { staged.len() };
        let label = if self.amend {
            "Amend last commit".to_string()
        } else if staged.is_empty() && n_commit > 0 {
            format!("Commit all {n_commit} file{}", if n_commit == 1 { "" } else { "s" })
        } else {
            format!("Commit {n_commit} file{}", if n_commit == 1 { "" } else { "s" })
        };
        let msg_len = self.commit_input.read(cx).text().lines().next().map(|l| l.chars().count()).unwrap_or(0);
        let ahead = self.git.ahead;
        let behind = self.git.behind;
        let upstream = self.git.upstream.is_some();
        let input = self.commit_input.clone().into_any_element();
        let mut list = div().id("git-list").flex().flex_col().flex_1().min_h_0().overflow_y_scroll().pb(px(8.));
        let section = |title: String, action: Option<(&'static str, &'static str, bool, Vec<String>)>, cx: &mut Context<Self>| {
            let t = cx.theme().clone();
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .h(px(26.))
                .mt(px(4.))
                .pl(px(12.))
                .pr(px(8.))
                .text_size(px(11.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(t.tx3)
                .child(title.to_uppercase())
                .child(spacer())
                .when_some(action, |d, (id, ic, stage, paths)| {
                    d.child(icon_button(id, ic, cx).on_click(cx.listener(move |w, _: &ClickEvent, _, cx| w.stage(paths.clone(), stage, cx))))
                })
        };
        if !staged.is_empty() {
            let paths: Vec<String> = staged.iter().map(|e| e.path.clone()).collect();
            list = list.child(section(format!("Staged · {}", staged.len()), Some(("git-unstage-all", "minus", false, paths)), cx));
            for (i, e) in staged.iter().enumerate() {
                list = list.child(self.git_row(("s", i), e, true, cx));
            }
        }
        if !unstaged.is_empty() {
            let paths: Vec<String> = unstaged.iter().map(|e| e.path.clone()).collect();
            list = list.child(section(format!("Changes · {}", unstaged.len()), Some(("git-stage-all", "plus", true, paths)), cx));
            for (i, e) in unstaged.iter().enumerate() {
                list = list.child(self.git_row(("u", i), e, false, cx));
            }
        }
        if !untracked.is_empty() {
            let paths: Vec<String> = untracked.iter().map(|e| e.path.clone()).collect();
            list = list.child(section(format!("Untracked · {}", untracked.len()), Some(("git-add-all", "plus", true, paths)), cx));
            for (i, e) in untracked.iter().enumerate() {
                list = list.child(self.git_row(("n", i), e, false, cx));
            }
        }
        if staged.is_empty() && unstaged.is_empty() && untracked.is_empty() {
            list = list.child(div().h(px(160.)).child(empty_state("check", "Working tree clean", "No changes since the last commit.", cx)));
        }
        let amend = self.amend;
        div()
            .flex()
            .flex_col()
            .size_full()
            .child(
                self.side_header("Changes", cx)
                    .when(upstream, |d| {
                        d.child(
                            div()
                                .id("git-pull")
                                .flex()
                                .items_center()
                                .gap(px(3.))
                                .h(px(24.))
                                .px(px(5.))
                                .rounded(px(5.))
                                .text_color(t.tx3)
                                .cursor_pointer()
                                .hover(|s| s.bg(t.bg4).text_color(t.tx))
                                .on_click(cx.listener(|w, _: &ClickEvent, _, cx| w.git_op("Pull", cx, |r| r.pull())))
                                .child(icon_sized("pull", 14., t.tx3))
                                .when(behind > 0, |d| d.child(behind.to_string())),
                        )
                        .child(
                            div()
                                .id("git-push")
                                .flex()
                                .items_center()
                                .gap(px(3.))
                                .h(px(24.))
                                .px(px(5.))
                                .rounded(px(5.))
                                .text_color(if ahead > 0 { t.ac } else { t.tx3 })
                                .cursor_pointer()
                                .hover(|s| s.bg(t.bg4).text_color(t.tx))
                                .on_click(cx.listener(|w, _: &ClickEvent, _, cx| w.git_op("Push", cx, |r| r.push())))
                                .child(icon_sized("push", 14., if ahead > 0 { t.ac } else { t.tx3 }))
                                .when(ahead > 0, |d| d.child(ahead.to_string())),
                        )
                    })
                    .child(icon_button("git-refresh", "restart", cx).on_click(cx.listener(|w, _: &ClickEvent, _, cx| w.refresh_git(cx)))),
            )
            .child(
                div()
                    .px(px(12.))
                    .pb(px(10.))
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(
                        self.input_box(input, cx).flex_col().items_stretch().child(
                            div()
                                .flex()
                                .justify_between()
                                .text_size(px(11.))
                                .text_color(if msg_len > 72 { t.warn } else { t.tx3 })
                                .child(format!("Summary {msg_len}/72"))
                                .child("⌘↵ commit"),
                        ),
                    )
                    .child(
                        button("git-commit", label, ButtonKind::Primary, n_commit == 0 && !amend, cx)
                            .w_full()
                            .on_click(cx.listener(|w, _: &ClickEvent, window, cx| w.do_commit(window, cx))),
                    )
                    .child(
                        div()
                            .id("git-amend")
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .text_size(px(12.))
                            .text_color(t.tx2)
                            .cursor_pointer()
                            .on_click(cx.listener(|w, _: &ClickEvent, _, cx| {
                                w.amend = !w.amend;
                                cx.notify();
                            }))
                            .child(checkbox(amend, cx))
                            .child("Amend last commit"),
                    ),
            )
            .child(div().h(px(1.)).bg(t.line))
            .child(list)
            .into_any_element()
    }

    fn tabs_bar(&self, left: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = cx.theme().clone();
        let focused = left == self.focus_left;
        let (tabs, active) = if focused { (&self.tabs, self.active) } else { self.other.as_ref().map(|o| (&o.tabs, o.active)).unwrap_or((&self.tabs, self.active)) };
        let split = self.other.is_some();
        let mut bar = div().id(if left { "tabs-l" } else { "tabs-r" }).flex().flex_none().items_stretch().h(px(36.)).bg(t.bg2).border_b_1().border_color(t.line).overflow_x_scroll();
        if let Some(tool) = self.tool.filter(|_| focused) {
            let (ic, label) = match tool {
                Tool::Routes => ("route", "Routes"),
                Tool::Artisan => ("zap", "Artisan"),
                Tool::Tests => ("flask", "Tests"),
                Tool::Models => ("layers", "Eloquent"),
                Tool::Quality => ("shield", "Code quality"),
                Tool::Tinker => ("terminal", "Tinker"),
                Tool::Env => ("key", "Environment"),
                Tool::Db => ("db", "Database"),
            };
            bar = bar.child(
                div()
                    .id("tool-tab")
                    .relative()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(7.))
                    .pl(px(12.))
                    .pr(px(6.))
                    .text_size(px(12.5))
                    .border_r_1()
                    .border_color(t.line)
                    .bg(t.bg)
                    .mb(px(-1.))
                    .text_color(t.tx)
                    .child(div().absolute().top_0().left_0().right_0().h(px(2.)).bg(t.ac))
                    .child(icon_sized(ic, 14., t.ac))
                    .child(label)
                    .child(
                        div()
                            .id("tool-tab-x")
                            .size(px(18.))
                            .rounded(px(4.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .hover(|s| s.bg(t.bg4))
                            .on_click(cx.listener(|w, _: &ClickEvent, window, cx| {
                                cx.stop_propagation();
                                w.close_tool(window, cx);
                            }))
                            .child(icon_sized("x", 12., t.tx3)),
                    ),
            );
        }
        let names: Vec<String> = tabs.iter().map(|t| t.path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default()).collect();
        for (i, tab) in tabs.iter().enumerate() {
            let on = Some(i) == active && (self.tool.is_none() || !focused);
            let on_accent = on && (focused || !split);
            let name = names[i].clone();
            let dup = names.iter().filter(|n| **n == name).count() > 1;
            let sub = dup.then(|| tab.path.parent().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().to_string()).unwrap_or_default());
            let dirty = tab.editor.read(cx).is_dirty();
            let errs = tab.editor.read(cx).diagnostics.iter().any(|d| d.severity == tusk_php::Severity::Error);
            let group: SharedString = format!("tab-{}-{i}", left as u8).into();
            let base = if left { 0 } else { 100_000 };
            bar = bar.child(
                div()
                    .id(("tab", base + i))
                    .group(group.clone())
                    .relative()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(7.))
                    .pl(px(12.))
                    .pr(px(6.))
                    .text_size(px(12.5))
                    .border_r_1()
                    .border_color(t.line)
                    .cursor_pointer()
                    .text_color(if on { t.tx } else { t.tx2 })
                    .when(on, |d| d.bg(t.bg).mb(px(-1.)).child(div().absolute().top_0().left_0().right_0().h(px(2.)).bg(if on_accent { t.ac } else { t.line2 })))
                    .when(!on, |d| d.hover(|s| s.bg(t.bg4).text_color(t.tx)))
                    .on_click(cx.listener(move |w, _: &ClickEvent, window, cx| {
                        w.focus_pane(left, window, cx);
                        w.activate(i, window, cx)
                    }))
                    .on_mouse_down(MouseButton::Middle, cx.listener(move |w, _, window, cx| {
                        w.focus_pane(left, window, cx);
                        w.close_tab(i, window, cx)
                    }))
                    .child(icon_sized("files", 14., t.file_color(&name, false)))
                    .child(div().when(errs, |d| d.text_color(t.err)).child(name))
                    .when_some(sub, |d, s| d.child(div().text_size(px(11.5)).text_color(t.tx3).child(s)))
                    .child(
                        div()
                            .id(("tab-x", base + i))
                            .size(px(18.))
                            .rounded(px(4.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_color(t.tx3)
                            .hover(|s| s.bg(t.bg4).text_color(t.tx))
                            .on_click(cx.listener(move |w, _: &ClickEvent, window, cx| {
                                cx.stop_propagation();
                                w.focus_pane(left, window, cx);
                                w.close_tab(i, window, cx);
                            }))
                            .when(dirty, |d| d.child(div().size(px(7.)).rounded_full().bg(t.tx2)))
                            .when(!dirty, |d| {
                                d.child(div().when(!on, |d| d.invisible().group_hover(group.clone(), |s| s.visible())).child(icon_sized("x", 12., t.tx3)))
                            }),
                    ),
            );
        }
        if !tabs.is_empty() && (!split || !left) {
            let (ic, tip_split) = if split { ("x", false) } else { ("split", true) };
            bar = bar.child(div().flex_1()).child(
                div().flex().flex_none().items_center().px(px(6.)).child(
                    div()
                        .id(if left { "split-btn-l" } else { "split-btn-r" })
                        .size(px(24.))
                        .rounded(px(5.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .hover(|s| s.bg(t.bg4))
                        .on_click(cx.listener(move |w, _: &ClickEvent, window, cx| {
                            if tip_split {
                                w.split_right(window, cx);
                            } else {
                                w.close_split(window, cx);
                            }
                        }))
                        .child(icon_sized(ic, 14., t.tx3)),
                ),
            );
        }
        bar
    }

    fn pane_view(&self, left: bool, cx: &mut Context<Self>) -> AnyElement {
        let focused = left == self.focus_left;
        let tab = if focused { self.active.and_then(|i| self.tabs.get(i)) } else { self.other.as_ref().and_then(|o| o.active.and_then(|i| o.tabs.get(i))) };
        let editor = tab.map(|t| t.editor.clone());
        let crumbs = self.crumbs(tab, cx);
        div()
            .id(if left { "pane-l" } else { "pane-r" })
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .when(!focused, |d| {
                d.capture_any_mouse_down(cx.listener(move |w, _: &MouseDownEvent, window, cx| w.focus_pane(left, window, cx)))
            })
            .child(self.tabs_bar(left, cx))
            .child(crumbs)
            .child(div().flex_1().min_h_0().children(editor))
            .into_any_element()
    }

    fn crumbs(&self, tab: Option<&Tab>, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = cx.theme().clone();
        let mut d = div().flex().flex_none().items_center().gap(px(3.)).h(px(28.)).px(px(14.)).text_size(px(12.)).text_color(t.tx3).whitespace_nowrap().overflow_hidden();
        let Some(tab) = tab else { return d };
        let rel = self.rel(&tab.path);
        let parts: Vec<&str> = rel.split('/').collect();
        for (i, p) in parts.iter().enumerate() {
            if i > 0 {
                d = d.child(icon_sized("chevr", 12., t.tx3));
            }
            d = d.child(div().text_color(if i + 1 == parts.len() { t.tx } else { t.tx2 }).child(p.to_string()));
        }
        let e = tab.editor.read(cx);
        let (class, member) = e.tree_symbols_at(e.selection().head);
        if let Some(c) = class {
            let short = c.rsplit('\\').next().unwrap_or(&c).to_string();
            d = d.child(icon_sized("chevr", 12., t.tx3)).child(div().flex().items_center().gap(px(5.)).text_color(t.tx2).child(sym_badge("C", t.ty)).child(short));
        }
        if let Some(m) = member {
            d = d.child(icon_sized("chevr", 12., t.tx3)).child(div().flex().items_center().gap(px(5.)).text_color(t.tx).child(sym_badge("M", t.fn_)).child(format!("{m}()")));
        }
        d
    }

    fn bottom_panel(&self, which: Bottom, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = cx.theme().clone();
        let (errs, warns) = self.problem_count(cx);
        let ptab = |id: &'static str, label: &'static str, on: bool, cx: &mut Context<Self>| {
            let t = cx.theme().clone();
            div()
                .id(id)
                .flex()
                .items_center()
                .gap(px(6.))
                .h(px(26.))
                .px(px(10.))
                .rounded(px(6.))
                .text_size(px(12.5))
                .cursor_pointer()
                .text_color(if on { t.tx } else { t.tx2 })
                .when(on, |d| d.bg(t.bg4))
                .hover(|s| s.bg(t.bg4).text_color(t.tx))
                .child(label)
        };
        let content: AnyElement = match which {
            Bottom::Terminal => match self.terminals.get(self.active_term) {
                Some((term, _)) => div().flex_1().min_h_0().child(term.clone()).into_any_element(),
                None => div().flex_1().into_any_element(),
            },
            Bottom::Problems => {
                let mut rows = div().id("problems").flex().flex_col().py(px(4.)).overflow_y_scroll().flex_1().min_h_0();
                let mut any = false;
                for (ti, tab) in self.tabs.iter().enumerate() {
                    let e = tab.editor.read(cx);
                    if e.diagnostics.is_empty() {
                        continue;
                    }
                    any = true;
                    let name = tab.path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                    let dir = self.rel(tab.path.parent().unwrap_or(&tab.path));
                    rows = rows.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .h(px(26.))
                            .px(px(10.))
                            .text_size(px(12.5))
                            .child(icon_sized("chevd", 14., t.tx3))
                            .child(icon_sized("files", 15., t.file_color(&name, false)))
                            .child(name)
                            .child(div().text_color(t.tx3).child(dir))
                            .child(chip(e.diagnostics.len().to_string(), Tone::Neutral, cx)),
                    );
                    for (di, d) in e.diagnostics.iter().enumerate().take(200) {
                        let p = e.buffer.offset_to_point(d.range.start);
                        let (ic, c) = match d.severity {
                            tusk_php::Severity::Error => ("err", t.err),
                            tusk_php::Severity::Warning => ("warn", t.warn),
                            tusk_php::Severity::Info => ("info", t.info),
                        };
                        let range = d.range.clone();
                        let ed = tab.editor.clone();
                        rows = rows.child(
                            div()
                                .id(("diag", ti * 10_000 + di))
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .h(px(26.))
                                .pl(px(34.))
                                .pr(px(10.))
                                .text_size(px(12.5))
                                .cursor_pointer()
                                .hover(|s| s.bg(t.bg4))
                                .on_click(cx.listener(move |w, _: &ClickEvent, window, cx| {
                                    w.activate(ti, window, cx);
                                    ed.update(cx, |e, cx| e.select_range(range.clone(), cx));
                                }))
                                .child(icon_sized(ic, 15., c))
                                .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().child(d.message.clone()))
                                .child(div().text_color(t.tx3).text_size(px(12.)).child(format!("{} · {}:{}", d.source, p.row + 1, p.column + 1))),
                        );
                    }
                }
                if !any {
                    rows = rows.child(div().flex().items_center().gap(px(8.)).h(px(32.)).px(px(14.)).text_size(px(12.5)).text_color(t.tx3).child(icon_sized("check", 15., t.ok)).child("No problems in open files"));
                }
                rows.into_any_element()
            }
            Bottom::Usages => self.usages_content(cx),
            Bottom::Debug => self.debug_content(cx),
            Bottom::History => {
                let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
                let mut rows = div().id("history").flex().flex_col().py(px(4.)).overflow_y_scroll().flex_1().min_h_0();
                for (i, c) in self.log.iter().enumerate() {
                    let hash = c.hash.clone();
                    rows = rows.child(
                        div()
                            .id(("commit", i))
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .h(px(26.))
                            .px(px(12.))
                            .text_size(px(12.5))
                            .whitespace_nowrap()
                            .cursor_pointer()
                            .hover(|s| s.bg(t.bg4))
                            .on_click(cx.listener(move |w, _: &ClickEvent, _, cx| {
                                cx.write_to_clipboard(gpui::ClipboardItem::new_string(hash.clone()));
                                w.flash(format!("Copied {}", &hash[..hash.len().min(10)]), Tone::Neutral, cx);
                            }))
                            .child(div().w(px(70.)).flex_none().font_family(MONO_FONT).text_size(px(11.5)).text_color(t.tx3).child(c.short.clone()))
                            .children(c.refs.iter().take(3).map(|r| chip(r.clone(), if r.starts_with("origin/") { Tone::Neutral } else { Tone::Accent }, cx)))
                            .child(div().flex_1().min_w_0().overflow_hidden().child(c.subject.clone()))
                            .child(div().w(px(140.)).flex_none().overflow_hidden().text_color(t.tx2).child(c.author.clone()))
                            .child(div().w(px(90.)).flex_none().text_color(t.tx3).text_size(px(12.)).child(relative_time(c.time, now))),
                    );
                }
                if self.log.is_empty() {
                    rows = rows.child(div().h(px(32.)).px(px(14.)).flex().items_center().text_size(px(12.5)).text_color(t.tx3).child("No commits yet"));
                }
                rows.into_any_element()
            }
        };
        let mut sessions = div().flex().items_center().gap(px(2.)).min_w_0().overflow_hidden();
        if which == Bottom::Terminal {
            for (i, (term, _)) in self.terminals.iter().enumerate() {
                let tm = term.read(cx);
                let on = i == self.active_term;
                let exited = tm.exited;
                let title = {
                    let raw = tm.title.clone();
                    match raw.split_once(" && ") {
                        Some((head, rest)) if head.starts_with("cd ") => rest.to_string(),
                        _ => raw,
                    }
                };
                let group: SharedString = format!("term-{i}").into();
                sessions = sessions.child(
                    div()
                        .id(("term", i))
                        .group(group.clone())
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(px(6.))
                        .h(px(24.))
                        .pl(px(8.))
                        .pr(px(4.))
                        .rounded(px(5.))
                        .text_size(px(12.))
                        .font_family(MONO_FONT)
                        .cursor_pointer()
                        .text_color(if on { t.tx } else { t.tx2 })
                        .when(on, |d| d.bg(t.bg4))
                        .hover(|s| s.bg(t.bg4))
                        .on_click(cx.listener(move |w, _: &ClickEvent, window, cx| {
                            w.active_term = i;
                            w.focus_terminal(window, cx);
                            cx.notify();
                        }))
                        .child(div().size(px(6.)).rounded_full().bg(match exited {
                            None => t.ok,
                            Some(0) => t.tx3,
                            Some(_) => t.err,
                        }))
                        .child(div().max_w(px(180.)).overflow_hidden().whitespace_nowrap().child(title))
                        .when_some(exited, |d, code| d.child(div().text_color(t.tx3).child(format!("exit {code}"))))
                        .child(
                            div()
                                .id(("term-x", i))
                                .size(px(16.))
                                .rounded(px(4.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .invisible()
                                .group_hover(group, |s| s.visible())
                                .hover(|s| s.bg(t.line))
                                .on_click(cx.listener(move |w, _: &ClickEvent, window, cx| {
                                    cx.stop_propagation();
                                    w.close_terminal(i, window, cx);
                                }))
                                .child(icon_sized("x", 11., t.tx3)),
                        ),
                );
            }
            sessions = sessions
                .child(icon_button("term-new", "plus", cx).on_click(cx.listener(|w, _: &ClickEvent, window, cx| w.new_terminal(None, window, cx))))
                .child(icon_button("term-test", "flask", cx).on_click(cx.listener(|w, _: &ClickEvent, window, cx| w.run_tests(window, cx))));
        }
        let h = self.bottom_h;
        div()
            .flex()
            .flex_col()
            .flex_none()
            .relative()
            .h(px(h))
            .border_t_1()
            .border_color(t.line)
            .bg(t.bg)
            .child(
                div()
                    .id("bottom-resize")
                    .absolute()
                    .top(px(-3.))
                    .left_0()
                    .right_0()
                    .h(px(6.))
                    .cursor(gpui::CursorStyle::ResizeRow)
                    .on_mouse_down(MouseButton::Left, cx.listener(|w, _, _, cx| {
                        w.resizing_bottom = true;
                        cx.stop_propagation();
                        cx.notify();
                    })),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(2.))
                    .h(px(34.))
                    .pl(px(8.))
                    .pr(px(6.))
                    .border_b_1()
                    .border_color(t.line)
                    .child(ptab("pt-terminal", "Terminal", which == Bottom::Terminal, cx).on_click(cx.listener(|w, _: &ClickEvent, window, cx| w.show_terminal(window, cx))))
                    .child(
                        ptab("pt-problems", "Problems", which == Bottom::Problems, cx)
                            .when(errs > 0, |d| d.child(chip(errs.to_string(), Tone::Err, cx).h(px(16.)).px(px(5.)).text_size(px(10.5))))
                            .when(warns > 0, |d| d.child(chip(warns.to_string(), Tone::Warn, cx).h(px(16.)).px(px(5.)).text_size(px(10.5))))
                            .on_click(cx.listener(|w, _: &ClickEvent, _, cx| {
                                w.set_bottom(Some(Bottom::Problems));
                                cx.notify();
                            })),
                    )
                    .child(ptab("pt-history", "Git history", which == Bottom::History, cx).on_click(cx.listener(|w, _: &ClickEvent, _, cx| {
                        w.set_bottom(Some(Bottom::History));
                        w.refresh_git(cx);
                        cx.notify();
                    })))
                    .when(self.debug.is_some() || which == Bottom::Debug, |d| {
                        d.child(ptab("pt-debug", "Debug", which == Bottom::Debug, cx).on_click(cx.listener(|w, _: &ClickEvent, _, cx| {
                            w.set_bottom(Some(Bottom::Debug));
                            cx.notify();
                        })))
                    })
                    .when(self.usages.is_some(), |d| {
                        d.child(ptab("pt-usages", "Usages", which == Bottom::Usages, cx).on_click(cx.listener(|w, _: &ClickEvent, _, cx| {
                            w.set_bottom(Some(Bottom::Usages));
                            cx.notify();
                        })))
                    })
                    .when(which == Bottom::Terminal, |d| d.child(div().w(px(1.)).h(px(16.)).mx(px(6.)).bg(t.line)).child(sessions))
                    .child(spacer())
                    .child(icon_button("pt-close", "x", cx).on_click(cx.listener(|w, _: &ClickEvent, window, cx| {
                        w.bottom = None;
                        w.focus_active_editor(window, cx);
                        cx.notify();
                    }))),
            )
            .child(content)
    }

    fn statusbar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = cx.theme().clone();
        let it = |id: &'static str, cx: &mut Context<Self>| {
            let t = cx.theme().clone();
            div().id(id).flex().flex_none().items_center().gap(px(5.)).h(px(20.)).px(px(6.)).rounded(px(4.)).hover(|s| s.bg(t.bg4).text_color(t.tx))
        };
        let (errs, warns) = self.problem_count(cx);
        let cursor = self.active_editor().map(|e| {
            let e = e.read(cx);
            let p = e.cursor_point();
            let sel = e.selection();
            let n = sel.end() - sel.start();
            let le = e.buffer.line_ending().label();
            (p.row + 1, p.column + 1, n, le)
        });
        let progress = self.index_progress();
        let index_label = match progress {
            Some((d, tot)) if tot > 0 => format!("Indexing {}%", d * 100 / tot.max(1)),
            Some(_) => "Indexing…".to_string(),
            None => self.index_summary.clone().unwrap_or_default(),
        };
        let has_project = self.root.is_some();
        let status = self.status.clone();
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(1.))
            .h(px(24.))
            .px(px(6.))
            .bg(t.bg2)
            .border_t_1()
            .border_color(t.line)
            .text_size(px(11.5))
            .text_color(t.tx2)
            .whitespace_nowrap()
            .overflow_hidden()
            .when_some(self.git.branch.clone().filter(|_| has_project), |d, b| {
                d.child(
                    it("sb-branch", cx)
                        .cursor_pointer()
                        .on_click(cx.listener(|w, _: &ClickEvent, window, cx| w.open_palette(crate::palette::PaletteMode::Branches, window, cx)))
                        .child(icon_sized("branch", 13., t.tx2))
                        .child(b),
                )
                .when(self.git.upstream.is_some(), |d| {
                    d.child(
                        it("sb-sync", cx)
                            .child(icon_sized("pull", 13., t.tx2))
                            .child(self.git.behind.to_string())
                            .child(icon_sized("push", 13., t.tx2))
                            .child(self.git.ahead.to_string()),
                    )
                })
            })
            .when(has_project, |d| {
                d.child(
                    it("sb-problems", cx)
                        .cursor_pointer()
                        .on_click(cx.listener(|_, _: &ClickEvent, window, cx| window.dispatch_action(Box::new(ShowProblems), cx)))
                        .child(div().flex().items_center().gap(px(4.)).text_color(if errs > 0 { t.err } else { t.tx3 }).child(icon_sized("err", 13., if errs > 0 { t.err } else { t.tx3 })).child(errs.to_string()))
                        .child(div().flex().items_center().gap(px(4.)).text_color(if warns > 0 { t.warn } else { t.tx3 }).child(icon_sized("warn", 13., if warns > 0 { t.warn } else { t.tx3 })).child(warns.to_string())),
                )
            })
            .when_some(status, |d, (msg, tone)| {
                let c = match tone {
                    Tone::Err => t.err,
                    Tone::Warn => t.warn,
                    Tone::Ok => t.ok,
                    _ => t.tx2,
                };
                d.child(div().ml(px(8.)).min_w_0().overflow_hidden().text_color(c).child(msg))
            })
            .child(spacer())
            .when_some(cursor, |d, (r, c, n, le)| {
                d.child(it("sb-pos", cx).cursor_pointer().on_click(cx.listener(|w, _: &ClickEvent, window, cx| w.open_palette(crate::palette::PaletteMode::Line, window, cx))).child(if n > 0 {
                    format!("{r}:{c} ({n} chars)")
                } else {
                    format!("{r}:{c}")
                }))
                .child(it("sb-enc", cx).child("UTF-8"))
                .child(it("sb-le", cx).child(le))
            })
            .when_some(self.framework.clone().filter(|_| has_project), |d, f| d.child(it("sb-fw", cx).child(f)))
            .when_some(self.php.clone().filter(|_| has_project), |d, v| d.child(it("sb-php", cx).child(format!("PHP {v}"))))
            .when(!index_label.is_empty(), |d| {
                d.child(
                    it("sb-index", cx)
                        .when(progress.is_some(), |d| d.text_color(t.ac))
                        .child(icon_sized(if progress.is_some() { "pulse" } else { "zap" }, 13., if progress.is_some() { t.ac } else { t.tx2 }))
                        .child(index_label),
                )
            })
    }

    fn empty_editor(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = cx.theme().clone();
        let row = |label: &'static str, keys: &'static str, cx: &mut Context<Self>| {
            let t = cx.theme().clone();
            div().flex().items_center().justify_between().gap(px(40.)).w(px(300.)).h(px(28.)).text_size(px(13.)).text_color(t.tx2).child(label).child(kbd(keys, cx))
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(18.))
            .bg(t.bg)
            .child(logo(&t, 56., t.bg).opacity(0.5))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(row("Search everywhere", "⇧⇧", cx))
                    .child(row("Go to file", "⌘P", cx))
                    .child(row("Go to symbol", "⌘⌥O", cx))
                    .child(row("Find in files", "⌘⇧F", cx))
                    .child(row("Run an action", "⌘⇧A", cx))
                    .child(row("Commit", "⌘K", cx)),
            )
            .into_any_element()
    }

    fn welcome(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = cx.theme().clone();
        let recent: Vec<PathBuf> = cx.global::<crate::project::AppState>().recent.iter().filter(|p| p.is_dir()).cloned().collect();
        let home = dirs::home_dir();
        let mut list = div().flex().flex_col().gap(px(2.));
        for (i, p) in recent.iter().enumerate() {
            let name = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
            let shown = match &home {
                Some(h) => p.strip_prefix(h).map(|r| format!("~/{}", r.display())).unwrap_or_else(|_| p.display().to_string()),
                None => p.display().to_string(),
            };
            let c = hash_color(&t, &name);
            let fw = crate::project::detect_framework(p);
            let p2 = p.clone();
            list = list.child(
                div()
                    .id(("recent", i))
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .h(px(52.))
                    .px(px(12.))
                    .rounded(px(8.))
                    .cursor_pointer()
                    .hover(|s| s.bg(t.bg4))
                    .on_click(cx.listener(move |w, _: &ClickEvent, window, cx| w.open_project(p2.clone(), window, cx)))
                    .child(
                        div()
                            .size(px(32.))
                            .flex_none()
                            .rounded(px(8.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .bg(c.opacity(0.16))
                            .text_color(c)
                            .text_size(px(13.))
                            .font_weight(FontWeight::BOLD)
                            .child(project_initials(&name)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(div().text_size(px(13.5)).font_weight(FontWeight::MEDIUM).text_color(t.tx).child(name))
                            .child(div().text_size(px(12.)).text_color(t.tx3).overflow_hidden().whitespace_nowrap().child(shown)),
                    )
                    .when_some(fw, |d, f| d.child(chip(f, Tone::Neutral, cx))),
            );
        }
        if recent.is_empty() {
            list = list.child(div().h(px(52.)).px(px(12.)).flex().items_center().text_size(px(13.)).text_color(t.tx3).child("Projects you open will show up here."));
        }
        let act = |id: &'static str, ic: &'static str, title: &'static str, sub: &'static str, accent: bool, cx: &mut Context<Self>| {
            let t = cx.theme().clone();
            div()
                .id(id)
                .flex()
                .flex_1()
                .items_center()
                .gap(px(12.))
                .px(px(16.))
                .py(px(14.))
                .rounded(px(10.))
                .border_1()
                .border_color(t.line)
                .bg(t.bg2)
                .cursor_pointer()
                .hover(|s| s.border_color(t.line2))
                .child(
                    div()
                        .size(px(34.))
                        .flex_none()
                        .rounded(px(8.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(if accent { t.acw } else { t.bg4 })
                        .text_color(if accent { t.ac } else { t.tx2 })
                        .child(icon_sized(ic, 18., if accent { t.ac } else { t.tx2 })),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .child(div().text_size(px(13.5)).font_weight(FontWeight::SEMIBOLD).text_color(t.tx).child(title))
                        .child(div().text_size(px(12.)).text_color(t.tx3).child(sub)),
                )
        };
        div()
            .id("welcome")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .bg(t.bg)
            .child(
                div()
                    .max_w(px(820.))
                    .w_full()
                    .mx_auto()
                    .px(px(40.))
                    .pt(px(56.))
                    .pb(px(32.))
                    .flex()
                    .flex_col()
                    .gap(px(28.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(16.))
                            .child(logo(&t, 40., t.bg))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .child(div().text_size(px(30.)).font_weight(FontWeight::BOLD).text_color(t.tx).child("Welcome to Tusk"))
                                    .child(div().text_size(px(13.5)).text_color(t.tx2).child("A fast PHP IDE written in Rust. Open a project to start.")),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(px(12.))
                            .child(act("w-open", "folder", "Open folder", "⌘O · pick a PHP project", true, cx).on_click(cx.listener(|w, _: &ClickEvent, window, cx| w.prompt_open_folder(window, cx))))
                            .child(act("w-actions", "command", "Run an action", "⌘⇧A · everything Tusk can do", false, cx).on_click(cx.listener(|w, _: &ClickEvent, window, cx| {
                                w.open_palette(crate::palette::PaletteMode::Actions, window, cx)
                            }))),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(8.))
                            .child(div().text_size(px(11.)).font_weight(FontWeight::SEMIBOLD).text_color(t.tx3).child("RECENT PROJECTS"))
                            .child(list),
                    ),
            )
            .into_any_element()
    }
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.theme().clone();
        let root = div()
            .id("workspace")
            .key_context("Workspace")
            .track_focus(&self.focus)
            .on_modifiers_changed(cx.listener(|w, ev: &ModifiersChangedEvent, window, cx| {
                let m = ev.modifiers;
                w.on_shift(m.shift, m.platform || m.control || m.alt || m.function, window, cx);
            }))
            .on_mouse_move(cx.listener(|w, ev: &gpui::MouseMoveEvent, window, cx| {
                if w.resizing_bottom {
                    let total = f32::from(window.viewport_size().height);
                    w.bottom_h = (total - f32::from(ev.position.y) - 24.).clamp(120., total - 200.);
                    cx.notify();
                }
                if let Some((side, x0, w0)) = w.resizing_panel {
                    let total = f32::from(window.viewport_size().width);
                    let dx = f32::from(ev.position.x) - x0;
                    let max = (total * 0.5).max(300.);
                    if side {
                        w.side_w = (w0 + dx).clamp(180., max);
                    } else {
                        w.right_w = (w0 - dx).clamp(200., max);
                    }
                    cx.notify();
                }
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(|w, _, _, cx| {
                if w.resizing_bottom || w.resizing_panel.is_some() {
                    w.resizing_bottom = false;
                    w.resizing_panel = None;
                    let (a, b, c) = (w.side_w, w.right_w, w.bottom_h);
                    crate::project::update_state(cx, |s| {
                        s.side_w = Some(a);
                        s.right_w = Some(b);
                        s.bottom_h = Some(c);
                    });
                    cx.notify();
                }
            }))
            .capture_key_down(cx.listener(|w, ev: &gpui::KeyDownEvent, _, cx| {
                w.last_shift = None;
                w.shift_clean = false;
                if w.project_menu && ev.keystroke.key == "escape" {
                    w.project_menu = false;
                    cx.stop_propagation();
                    cx.notify();
                }
            }));
        let root = self.register_actions(root, cx);
        let palette = self.palette().cloned();
        let body: AnyElement = if self.root.is_none() {
            self.welcome(cx)
        } else {
            let side: Option<AnyElement> = self.side_open.then(|| match self.side {
                Side::Explorer => self.explorer(cx),
                Side::Search => self.search_panel(cx),
                Side::Git => self.git_panel(cx),
            });
            let tool_view: Option<AnyElement> = match self.tool {
                Some(Tool::Routes) => self.routes_view.as_ref().map(|(v, _)| v.clone().into_any_element()),
                Some(Tool::Artisan) => self.artisan_view.as_ref().map(|(v, _)| v.clone().into_any_element()),
                Some(Tool::Tests) => self.tests_view.as_ref().map(|(v, _)| v.clone().into_any_element()),
                Some(Tool::Models) => self.models_view.as_ref().map(|(v, _)| v.clone().into_any_element()),
                Some(Tool::Tinker) => self.tinker_view.as_ref().map(|(v, _)| v.clone().into_any_element()),
                Some(Tool::Env) => self.env_view.as_ref().map(|(v, _)| v.clone().into_any_element()),
                Some(Tool::Db) => self.db_view.as_ref().map(|(v, _)| v.clone().into_any_element()),
                Some(Tool::Quality) => self.analysis_view.as_ref().map(|(v, _)| v.clone().into_any_element()),
                None => None,
            };
            let split = self.other.is_some() && tool_view.is_none();
            let main: AnyElement = match self.active.and_then(|i| self.tabs.get(i)) {
                _ if tool_view.is_some() => div().flex().flex_col().flex_1().min_h_0().children(tool_view).into_any_element(),
                _ if split => div().flex().flex_1().min_h_0().child(self.pane_view(true, cx)).child(div().w(px(1.)).flex_none().bg(t.line)).child(self.pane_view(false, cx)).into_any_element(),
                Some(tab) => div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .child(self.crumbs(Some(tab), cx))
                    .child(div().flex_1().min_h_0().child(tab.editor.clone()))
                    .into_any_element(),
                None => self.empty_editor(cx),
            };
            div()
                .flex()
                .flex_1()
                .min_h_0()
                .child(self.rail(cx))
                .when_some(side, |d, s| {
                    d.child(
                        div()
                            .relative()
                            .flex()
                            .flex_col()
                            .flex_none()
                            .w(px(self.side_w))
                            .bg(t.bg2)
                            .border_r_1()
                            .border_color(t.line)
                            .overflow_hidden()
                            .child(s)
                            .child(self.panel_handle(true, cx)),
                    )
                })
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .bg(t.bg)
                        .when(!split && (!self.tabs.is_empty() || self.tool.is_some()), |d| d.child(self.tabs_bar(self.focus_left, cx)))
                        .child(main)
                        .when_some(self.bottom, |d, b| d.child(self.bottom_panel(b, cx))),
                )
                .when_some(self.right_open.then(|| self.tasks_view.as_ref().map(|(v, _)| v.clone())).flatten(), |d, v| {
                    d.child(
                        div()
                            .relative()
                            .flex()
                            .flex_col()
                            .flex_none()
                            .w(px(self.right_w))
                            .bg(t.bg2)
                            .border_l_1()
                            .border_color(t.line)
                            .overflow_hidden()
                            .child(v)
                            .child(self.panel_handle(false, cx)),
                    )
                })
                .child(self.right_rail(cx))
                .into_any_element()
        };
        let _ = window;
        root.relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(t.bg)
            .text_color(t.tx)
            .font_family(UI_FONT)
            .text_size(px(13.))
            .child(self.titlebar(cx))
            .child(body)
            .child(self.statusbar(cx))
            .children(self.tree_menu_el(cx))
            .children(self.name_prompt_el(cx))
            .when_some(self.settings_view.as_ref().map(|(v, _)| v.clone()), |d, v| {
                d.child(
                    div()
                        .id("settings-scrim")
                        .absolute()
                        .inset_0()
                        .bg(t.scrim)
                        .flex()
                        .justify_center()
                        .items_center()
                        .on_click(cx.listener(|w, _: &ClickEvent, window, cx| w.close_settings(window, cx)))
                        .child(div().id("settings-wrap").on_click(|_, _, cx| cx.stop_propagation()).child(v)),
                )
            })
            .when_some(palette, |d, p| {
                d.child(
                    div()
                        .id("scrim")
                        .absolute()
                        .inset_0()
                        .bg(t.scrim)
                        .flex()
                        .justify_center()
                        .pt(relative(0.12))
                        .on_click(cx.listener(|w, _: &ClickEvent, window, cx| w.close_palette(window, cx)))
                        .child(div().id("palette-wrap").on_click(|_, _, cx| cx.stop_propagation()).child(p)),
                )
            })
    }
}
