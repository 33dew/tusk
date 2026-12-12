use std::collections::HashMap;
use std::ops::Range;
use std::path::PathBuf;
use std::sync::{Arc, RwLock};

use gpui::{AnyElement, ClickEvent, Context, InteractiveElement, IntoElement, ParentElement, StatefulInteractiveElement, Styled, Task, Window, div, prelude::FluentBuilder, px};
use tusk_php::usages::{Target, Usage, target_at, usages_in};
use tusk_php::{Document, Index, Location};

use super::{Bottom, Workspace};
use crate::theme::{ActiveTheme, MONO_FONT};
use crate::ui::{Tone, chip, icon_sized};

pub struct UsagesState {
    pub target: Target,
    pub results: Vec<Usage>,
    pub searching: bool,
    pub scanned: usize,
}

pub fn valid_identifier(s: &str) -> bool {
    let mut c = s.chars();
    matches!(c.next(), Some(ch) if ch.is_ascii_alphabetic() || ch == '_' || !ch.is_ascii()) && c.all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || !ch.is_ascii())
}

pub fn apply_ranges(text: &str, ranges: &[Range<usize>], new: &str) -> String {
    let mut sorted: Vec<&Range<usize>> = ranges.iter().collect();
    sorted.sort_by_key(|r| r.start);
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    for r in sorted {
        if r.start < last || r.end > text.len() {
            continue;
        }
        out.push_str(&text[last..r.start]);
        out.push_str(new);
        last = r.end;
    }
    out.push_str(&text[last..]);
    out
}

fn skip_dir(rel: &str) -> bool {
    ["vendor/", "node_modules/", "storage/", "bootstrap/cache/", ".git/"].iter().any(|p| rel.starts_with(p))
}

impl Workspace {
    fn caret_target(&self, cx: &Context<Self>) -> Option<Target> {
        let tab = self.active.and_then(|i| self.tabs.get(i))?;
        let ed = tab.editor.read(cx);
        let doc = ed.doc_tree()?;
        let idx = self.index.read().ok()?;
        target_at(doc, &ed.text(), &idx, &tab.path, ed.selection().head)
    }

    fn search_task(&self, target: Target, cx: &Context<Self>) -> Task<(Vec<Usage>, usize)> {
        let open: HashMap<PathBuf, String> = self.all_tabs().map(|t| (t.path.clone(), t.editor.read(cx).text().to_string())).collect();
        let files: Vec<PathBuf> = if target.is_local() {
            vec![target.def.path.clone()]
        } else {
            let root = self.root.clone().unwrap_or_default();
            let mut v: Vec<PathBuf> = self.files.iter().filter(|r| r.ends_with(".php") && !skip_dir(r)).map(|r| root.join(r)).collect();
            for p in open.keys() {
                if p.extension().is_some_and(|e| e == "php") && !v.contains(p) {
                    v.push(p.clone());
                }
            }
            v
        };
        let index: Arc<RwLock<Index>> = self.index.clone();
        cx.background_executor().spawn(async move {
            let mut out = Vec::new();
            let mut scanned = 0;
            for f in files {
                let src = match open.get(&f) {
                    Some(s) => s.clone(),
                    None => match std::fs::read_to_string(&f) {
                        Ok(s) => s,
                        Err(_) => continue,
                    },
                };
                if !target.might_contain(&src) {
                    continue;
                }
                scanned += 1;
                let mut doc = Document::new();
                doc.parse(&src);
                let Some(tree) = doc.tree() else { continue };
                let Ok(idx) = index.read() else { continue };
                out.extend(usages_in(tree, &src, &idx, &f, &target));
            }
            out.sort_by(|a, b| a.path.cmp(&b.path).then(a.range.start.cmp(&b.range.start)));
            (out, scanned)
        })
    }

    pub fn find_usages(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let _ = window;
        let Some(target) = self.caret_target(cx) else {
            self.flash("No PHP symbol at the caret", Tone::Warn, cx);
            return;
        };
        self.usages = Some(UsagesState { target: target.clone(), results: Vec::new(), searching: true, scanned: 0 });
        self.set_bottom(Some(Bottom::Usages));
        let task = self.search_task(target, cx);
        cx.spawn(async move |this, cx| {
            let (results, scanned) = task.await;
            let _ = this.update(cx, |w, cx| {
                if let Some(u) = w.usages.as_mut() {
                    u.results = results;
                    u.searching = false;
                    u.scanned = scanned;
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub fn start_rename_symbol(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.caret_target(cx) {
            Some(t) => self.start_name_prompt(super::fileops::NameKind::Symbol(t), window, cx),
            None => {
                if let Some(p) = self.active.and_then(|i| self.tabs.get(i)).map(|t| t.path.clone()) {
                    self.start_name_prompt(super::fileops::NameKind::Rename(p), window, cx);
                }
            }
        }
    }

    pub fn rename_symbol(&mut self, target: Target, new_name: String, window: &mut Window, cx: &mut Context<Self>) {
        let task = self.search_task(target.clone(), cx);
        self.flash(format!("Renaming {}…", target.label()), Tone::Neutral, cx);
        cx.spawn_in(window, async move |this, cx| {
            let (results, _) = task.await;
            let _ = this.update_in(cx, |w, window, cx| w.apply_rename(target, new_name, results, window, cx));
        })
        .detach();
    }

    fn apply_rename(&mut self, target: Target, new_name: String, results: Vec<Usage>, window: &mut Window, cx: &mut Context<Self>) {
        let skipped = results.iter().filter(|u| !u.exact).count();
        let mut by_file: HashMap<PathBuf, Vec<Range<usize>>> = HashMap::new();
        for u in results.iter().filter(|u| u.exact) {
            by_file.entry(u.path.clone()).or_default().push(u.range.clone());
        }
        let mut count = 0;
        let mut failed = Vec::new();
        for (path, ranges) in &by_file {
            count += ranges.len();
            if let Some(tab) = self.all_tabs().find(|t| &t.path == path) {
                let ed = tab.editor.clone();
                let changes: Vec<(Range<usize>, String)> = ranges.iter().map(|r| (r.clone(), new_name.clone())).collect();
                ed.update(cx, |e, cx| e.apply_changes(changes, cx));
                continue;
            }
            let res = std::fs::read_to_string(path).and_then(|src| std::fs::write(path, apply_ranges(&src, ranges, &new_name)));
            match res {
                Ok(()) => {
                    if let Ok(src) = std::fs::read_to_string(path)
                        && let Ok(mut g) = self.index.write()
                    {
                        g.update_file(path.clone(), tusk_php::index::extract(&src, Arc::new(path.clone()), false));
                    }
                }
                Err(e) => failed.push(format!("{}: {e}", self.rel(path))),
            }
        }
        let tabs: Vec<_> = self.all_tabs().filter(|t| by_file.contains_key(&t.path)).map(|t| t.editor.clone()).collect();
        for ed in tabs {
            let e = ed.read(cx);
            if let (Some(p), Some(s)) = (e.path.clone(), e.extract_symbols())
                && let Ok(mut g) = self.index.write()
            {
                g.update_file(p, s);
            }
        }
        let def_path = target.def.path.clone();
        let mut moved = None;
        if target.kind == tusk_php::usages::TargetKind::Class
            && def_path.file_stem().is_some_and(|s| s.to_string_lossy() == target.name)
            && let Some(parent) = def_path.parent()
        {
            let ext = def_path.extension().map(|e| e.to_string_lossy().to_string()).unwrap_or_else(|| "php".into());
            let new_path = parent.join(format!("{new_name}.{ext}"));
            if !new_path.exists() {
                if let Some(t) = self.all_tabs().find(|t| t.path == def_path) {
                    let ed = t.editor.clone();
                    let _ = ed.update(cx, |e, cx| e.save(cx));
                }
                if self.move_path_to(&def_path, &new_path, cx).is_ok() {
                    moved = Some(new_path);
                }
            }
        }
        let files = by_file.len();
        let mut msg = format!("Renamed {count} occurrence{} in {files} file{}", if count == 1 { "" } else { "s" }, if files == 1 { "" } else { "s" });
        if let Some(p) = &moved {
            msg.push_str(&format!(" · file → {}", p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default()));
        }
        if skipped > 0 {
            msg.push_str(&format!(" · {skipped} dynamic call{} left unchanged (see Usages)", if skipped == 1 { "" } else { "s" }));
        }
        if !failed.is_empty() {
            self.flash(format!("Rename failed for {}", failed.join(", ")), Tone::Err, cx);
        } else {
            self.flash(msg, if skipped > 0 { Tone::Warn } else { Tone::Ok }, cx);
        }
        if skipped > 0 {
            let mut t = target.clone();
            t.name = new_name;
            if let Some(p) = moved {
                t.def.path = p;
            }
            self.usages = Some(UsagesState {
                target: t,
                results: results.into_iter().filter(|u| !u.exact).collect(),
                searching: false,
                scanned: 0,
            });
            self.set_bottom(Some(Bottom::Usages));
        }
        self.refresh_git(cx);
        self.focus_active_editor(window, cx);
        cx.notify();
    }

    fn open_usage(&mut self, u: &Usage, window: &mut Window, cx: &mut Context<Self>) {
        self.push_history(cx);
        self.open_location(Location { path: u.path.clone(), range: u.range.clone(), line: u.line }, window, cx);
        if let Some(ed) = self.active_editor().cloned() {
            let r = u.range.clone();
            ed.update(cx, |e, cx| e.select_range(r, cx));
        }
    }

    pub fn usages_content(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = cx.theme().clone();
        let Some(u) = self.usages.as_ref() else {
            return div().p(px(14.)).text_size(px(12.5)).text_color(t.tx3).child("Put the caret on a class, method, property or variable and press ⌥F7").into_any_element();
        };
        let exact = u.results.iter().filter(|r| r.exact).count();
        let dynamic = u.results.len() - exact;
        let files = {
            let mut f: Vec<&PathBuf> = u.results.iter().map(|r| &r.path).collect();
            f.dedup();
            f.len()
        };
        let header = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.))
            .h(px(30.))
            .px(px(12.))
            .border_b_1()
            .border_color(t.line)
            .text_size(px(12.5))
            .child(div().text_color(t.tx3).child(format!("Usages of {}", u.target.kind_label())))
            .child(div().font_family(MONO_FONT).text_color(t.tx).child(u.target.label()))
            .child(div().text_color(t.tx3).child(if u.searching {
                "searching…".to_string()
            } else {
                format!("{} in {} file{}", u.results.len(), files, if files == 1 { "" } else { "s" })
            }))
            .when(dynamic > 0, |d| d.child(chip(format!("{dynamic} dynamic"), Tone::Warn, cx)));
        let mut rows = div().id("usages").flex().flex_col().py(px(4.)).overflow_y_scroll().flex_1().min_h_0();
        let mut last: Option<&PathBuf> = None;
        for (i, r) in u.results.iter().enumerate().take(2000) {
            if last != Some(&r.path) {
                last = Some(&r.path);
                let name = r.path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                let dir = self.rel(r.path.parent().unwrap_or(&r.path));
                let n = u.results.iter().filter(|x| x.path == r.path).count();
                rows = rows.child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(px(8.))
                        .h(px(26.))
                        .px(px(10.))
                        .text_size(px(12.5))
                        .child(icon_sized("files", 15., t.file_color(&name, false)))
                        .child(name)
                        .child(div().text_color(t.tx3).child(dir))
                        .child(chip(n.to_string(), Tone::Neutral, cx)),
                );
            }
            let line = r.line_text.trim_end();
            let lead = line.len() - line.trim_start().len();
            let col = r.col.min(line.len());
            let end = (col + (r.range.end - r.range.start)).min(line.len());
            let (a, b, c) = if col >= lead && line.is_char_boundary(col) && line.is_char_boundary(end) {
                (&line[lead..col], &line[col..end], &line[end..])
            } else {
                (line.trim_start(), "", "")
            };
            let usage = r.clone();
            rows = rows.child(
                div()
                    .id(("usage", i))
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(8.))
                    .h(px(24.))
                    .pl(px(34.))
                    .pr(px(10.))
                    .text_size(px(12.5))
                    .whitespace_nowrap()
                    .cursor_pointer()
                    .hover(|s| s.bg(t.bg4))
                    .on_click(cx.listener(move |w, _: &ClickEvent, window, cx| w.open_usage(&usage, window, cx)))
                    .child(div().w(px(40.)).flex_none().text_color(t.tx3).font_family(MONO_FONT).text_size(px(11.5)).child((r.line + 1).to_string()))
                    .child(
                        div()
                            .flex()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .font_family(MONO_FONT)
                            .text_size(px(12.))
                            .text_color(t.tx2)
                            .child(a.to_string())
                            .child(div().bg(t.warn.opacity(0.25)).text_color(t.tx).rounded(px(2.)).child(b.to_string()))
                            .child(c.to_string()),
                    )
                    .when(r.is_decl, |d| d.child(chip("declaration", Tone::Neutral, cx)))
                    .when(!r.exact, |d| d.child(chip("dynamic", Tone::Warn, cx))),
            );
        }
        if !u.searching && u.results.is_empty() {
            rows = rows.child(div().px(px(14.)).py(px(8.)).text_size(px(12.5)).text_color(t.tx3).child("No usages found"));
        }
        div().flex().flex_col().flex_1().min_h_0().child(header).child(rows).into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identifiers() {
        assert!(valid_identifier("totalPrice"));
        assert!(valid_identifier("_x1"));
        assert!(!valid_identifier("1x"));
        assert!(!valid_identifier("a-b"));
        assert!(!valid_identifier(""));
    }

    #[test]
    fn applies_ranges() {
        assert_eq!(apply_ranges("a foo b foo", &[8..11, 2..5], "bar"), "a bar b bar");
    }
}
