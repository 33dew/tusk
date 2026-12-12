use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui::{
    AnyElement, AppContext, ClickEvent, ClipboardItem, Context, Entity, InteractiveElement, IntoElement, MouseButton, ParentElement,
    Pixels, Point, PromptLevel, Render, StatefulInteractiveElement, Styled, Subscription, Window, anchored, deferred, div,
    prelude::FluentBuilder, px, relative,
};

use super::Workspace;
use crate::editor::{Editor, EditorEvent};
use crate::project::{list_files, php_stub};
use crate::theme::{ActiveTheme, MONO_FONT};
use crate::ui::{Tone, icon_sized};

#[derive(Clone)]
pub enum NameKind {
    NewFile(PathBuf),
    NewFolder(PathBuf),
    Rename(PathBuf),
    Symbol(tusk_php::usages::Target),
}

pub struct NamePrompt {
    pub kind: NameKind,
    pub input: Entity<Editor>,
    pub error: Option<String>,
    _sub: Subscription,
}

pub struct TreeMenu {
    pub path: PathBuf,
    pub is_dir: bool,
    pub pos: Point<Pixels>,
}

#[derive(Clone)]
pub struct DraggedPath {
    pub path: PathBuf,
    pub name: String,
    pub is_dir: bool,
}

pub struct DragPreview(String, bool);

impl Render for DragPreview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.theme();
        div()
            .flex()
            .items_center()
            .gap(px(6.))
            .px(px(8.))
            .py(px(3.))
            .rounded(px(5.))
            .bg(t.bg3)
            .border_1()
            .border_color(t.ac)
            .text_size(px(12.5))
            .text_color(t.tx)
            .child(icon_sized(if self.1 { "folder" } else { "files" }, 14., t.tx2))
            .child(self.0.clone())
    }
}

pub fn drag_preview(d: &DraggedPath, cx: &mut gpui::App) -> Entity<DragPreview> {
    cx.new(|_| DragPreview(d.name.clone(), d.is_dir))
}

pub fn remap(path: &Path, old: &Path, new: &Path) -> Option<PathBuf> {
    path.strip_prefix(old).ok().map(|rest| if rest.as_os_str().is_empty() { new.to_path_buf() } else { new.join(rest) })
}

pub fn validate_name(name: &str) -> Result<(), String> {
    let n = name.trim();
    if n.is_empty() {
        return Err("Name cannot be empty".into());
    }
    if n.starts_with('/') || n.split('/').any(|s| s == ".." || s == ".") {
        return Err("Use a relative name without . or ..".into());
    }
    if n.contains('\0') {
        return Err("Invalid character".into());
    }
    Ok(())
}

pub fn rename_class(content: &str, old: &str, new: &str) -> Option<String> {
    let re = regex::Regex::new(&format!(r"(?m)^((?:final\s+|abstract\s+|readonly\s+)*(?:class|interface|trait|enum)\s+){}\b", regex::escape(old))).ok()?;
    let m = re.captures(content)?;
    let whole = m.get(0)?;
    let prefix = m.get(1)?.as_str();
    Some(format!("{}{}{}{}", &content[..whole.start()], prefix, new, &content[whole.end()..]))
}

impl Workspace {
    pub fn open_tree_menu(&mut self, path: PathBuf, is_dir: bool, pos: Point<Pixels>, cx: &mut Context<Self>) {
        self.name_prompt = None;
        self.tree_menu = Some(TreeMenu { path, is_dir, pos });
        cx.notify();
    }

    pub fn start_name_prompt(&mut self, kind: NameKind, window: &mut Window, cx: &mut Context<Self>) {
        self.tree_menu = None;
        let (initial, select) = match &kind {
            NameKind::Rename(p) => {
                let name = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                let stem = if p.is_dir() { name.len() } else { name.rfind('.').filter(|i| *i > 0).unwrap_or(name.len()) };
                (name, 0..stem)
            }
            NameKind::NewFile(_) => ("NewClass.php".to_string(), 0..8),
            NameKind::NewFolder(_) => (String::new(), 0..0),
            NameKind::Symbol(t) => (t.name.clone(), 0..t.name.len()),
        };
        let input = cx.new(|cx| {
            let mut e = Editor::single_line("Name", cx);
            e.set_text(&initial, cx);
            e.select_range(select, cx);
            e.flash_row = None;
            e
        });
        let sub = cx.subscribe_in(&input, window, |w, _, ev: &EditorEvent, window, cx| match ev {
            EditorEvent::Submit => w.apply_name_prompt(window, cx),
            EditorEvent::Cancel => {
                w.name_prompt = None;
                w.focus_active_editor(window, cx);
                cx.notify();
            }
            EditorEvent::Edited => {
                if let Some(p) = w.name_prompt.as_mut() {
                    p.error = None;
                }
                cx.notify();
            }
            _ => {}
        });
        let focus = input.read(cx).focus.clone();
        window.focus(&focus, cx);
        self.name_prompt = Some(NamePrompt { kind, input, error: None, _sub: sub });
        cx.notify();
    }

    fn prompt_error(&mut self, msg: impl Into<String>, cx: &mut Context<Self>) {
        if let Some(p) = self.name_prompt.as_mut() {
            p.error = Some(msg.into());
        }
        cx.notify();
    }

    pub(super) fn apply_name_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = self.name_prompt.as_ref() else { return };
        let name = p.input.read(cx).text().trim().to_string();
        let kind = p.kind.clone();
        if let Err(e) = validate_name(&name) {
            return self.prompt_error(e, cx);
        }
        match kind {
            NameKind::NewFile(dir) => {
                let path = dir.join(&name);
                if path.exists() {
                    return self.prompt_error(format!("{name} already exists"), cx);
                }
                if let Some(parent) = path.parent()
                    && let Err(e) = std::fs::create_dir_all(parent)
                {
                    return self.prompt_error(e.to_string(), cx);
                }
                let root = self.root.clone().unwrap_or_else(|| dir.clone());
                let content = if path.extension().is_some_and(|e| e == "php") { php_stub(&root, &path) } else { String::new() };
                if let Err(e) = std::fs::write(&path, content) {
                    return self.prompt_error(e.to_string(), cx);
                }
                self.name_prompt = None;
                self.after_fs_change(Some(&path), cx);
                self.open_file(path, true, window, cx);
            }
            NameKind::NewFolder(dir) => {
                let path = dir.join(&name);
                if path.exists() {
                    return self.prompt_error(format!("{name} already exists"), cx);
                }
                if let Err(e) = std::fs::create_dir_all(&path) {
                    return self.prompt_error(e.to_string(), cx);
                }
                self.name_prompt = None;
                self.after_fs_change(Some(&path), cx);
                self.focus_active_editor(window, cx);
            }
            NameKind::Symbol(target) => {
                let name = name.trim_start_matches('$').to_string();
                if !super::usages::valid_identifier(&name) {
                    return self.prompt_error("Not a valid PHP identifier", cx);
                }
                self.name_prompt = None;
                if name != target.name {
                    self.rename_symbol(target, name, window, cx);
                } else {
                    self.focus_active_editor(window, cx);
                }
            }
            NameKind::Rename(old) => {
                let Some(parent) = old.parent() else { return };
                let new = parent.join(&name);
                if new == old {
                    self.name_prompt = None;
                    self.focus_active_editor(window, cx);
                    cx.notify();
                    return;
                }
                if new.exists() && !same_file_ignoring_case(&old, &new) {
                    return self.prompt_error(format!("{name} already exists"), cx);
                }
                if let Err(e) = self.move_path_to(&old, &new, cx) {
                    return self.prompt_error(e, cx);
                }
                self.name_prompt = None;
                self.focus_active_editor(window, cx);
            }
        }
        cx.notify();
    }

    pub(super) fn move_path_to(&mut self, old: &Path, new: &Path, cx: &mut Context<Self>) -> Result<(), String> {
        let dirty: Vec<(gpui::Entity<crate::editor::Editor>, PathBuf)> =
            self.all_tabs().filter(|t| t.path.starts_with(old) && t.editor.read(cx).is_dirty()).map(|t| (t.editor.clone(), t.path.clone())).collect();
        for (ed, p) in dirty {
            ed.update(cx, |e, cx| e.save(cx)).map_err(|e| format!("Could not save {}: {e}", p.display()))?;
        }
        if let Some(parent) = new.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        std::fs::rename(old, new).map_err(|e| e.to_string())?;
        let old_stem = old.file_stem().map(|s| s.to_string_lossy().to_string());
        let new_stem = new.file_stem().map(|s| s.to_string_lossy().to_string());
        let is_php = new.extension().is_some_and(|e| e == "php") && old.extension().is_some_and(|e| e == "php");
        for t in self.tabs.iter_mut().chain(self.other.iter_mut().flat_map(|o| o.tabs.iter_mut())) {
            if let Some(np) = remap(&t.path, old, new) {
                t.path = np.clone();
                t.editor.update(cx, |e, _| e.path = Some(np));
            }
        }
        for h in self.history.iter_mut() {
            if let Some(np) = remap(&h.0, old, new) {
                h.0 = np;
            }
        }
        if let Some(tree) = self.tree.as_mut() {
            let moved: Vec<PathBuf> = tree.expanded.iter().filter_map(|p| remap(p, old, new)).collect();
            tree.expanded.retain(|p| !p.starts_with(old));
            tree.expanded.extend(moved);
        }
        if let Some(ext) = self.external.remove(old) {
            self.external.insert(new.to_path_buf(), ext);
        }
        let mut renamed_class = None;
        if is_php && new.is_file()
            && let (Some(o), Some(n)) = (old_stem, new_stem)
            && o != n
            && let Ok(content) = std::fs::read_to_string(new)
            && let Some(updated) = rename_class(&content, &o, &n)
            && std::fs::write(new, &updated).is_ok()
        {
            let eds: Vec<_> = self.all_tabs().filter(|t| t.path == new).map(|t| t.editor.clone()).collect();
            for ed in eds {
                ed.update(cx, |e, cx| e.reload_from_disk(&updated, cx));
            }
            renamed_class = Some(n);
        }
        self.reindex_moved(old, new);
        self.after_fs_change(Some(new), cx);
        let msg = match renamed_class {
            Some(c) => format!("Renamed to {} (class {c})", self.rel(new)),
            None => format!("Moved to {}", self.rel(new)),
        };
        self.flash(msg, Tone::Neutral, cx);
        Ok(())
    }

    fn reindex_moved(&mut self, old: &Path, new: &Path) {
        let Ok(mut g) = self.index.write() else { return };
        let files: Vec<PathBuf> = if new.is_dir() {
            walk_php(new)
        } else {
            vec![new.to_path_buf()]
        };
        for f in files {
            let Some(rel) = f.strip_prefix(new).ok() else { continue };
            let oldf = if rel.as_os_str().is_empty() { old.to_path_buf() } else { old.join(rel) };
            g.remove_file(&oldf);
            if f.extension().is_some_and(|e| e == "php")
                && let Ok(src) = std::fs::read_to_string(&f)
            {
                g.update_file(f.clone(), tusk_php::index::extract(&src, Arc::new(f.clone()), false));
            }
        }
    }

    pub fn delete_path(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.tree_menu = None;
        let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        let what = if path.is_dir() { "folder" } else { "file" };
        let rx = window.prompt(
            PromptLevel::Warning,
            &format!("Move {what} “{name}” to Trash?"),
            Some(&self.rel(&path)),
            &["Move to Trash", "Cancel"],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            if rx.await != Ok(0) {
                return;
            }
            let _ = this.update_in(cx, |w, window, cx| {
                if let Err(e) = trash::delete(&path) {
                    w.flash(format!("Could not delete: {e}"), Tone::Err, cx);
                    return;
                }
                let doomed: Vec<usize> = w.tabs.iter().enumerate().filter(|(_, t)| t.path.starts_with(&path)).map(|(i, _)| i).collect();
                for i in doomed.into_iter().rev() {
                    w.tabs.remove(i);
                    w.active = match w.active {
                        _ if w.tabs.is_empty() => None,
                        Some(a) if a > i => Some(a - 1),
                        Some(a) if a == i => Some(i.min(w.tabs.len() - 1)),
                        other => other,
                    };
                }
                if let Some(o) = w.other.as_mut() {
                    o.tabs.retain(|t| !t.path.starts_with(&path));
                    o.active = o.active.map(|a| a.min(o.tabs.len().saturating_sub(1))).filter(|_| !o.tabs.is_empty());
                }
                w.collapse_empty_pane(window, cx);
                w.history.retain(|h| !h.0.starts_with(&path));
                w.external.retain(|p, _| !p.starts_with(&path));
                if let Ok(mut g) = w.index.write() {
                    let gone: Vec<PathBuf> = g.files().filter(|p| p.starts_with(&path)).cloned().collect();
                    for p in gone {
                        g.remove_file(&p);
                    }
                }
                match w.active {
                    Some(a) => w.activate(a, window, cx),
                    None => w.focus_active_editor(window, cx),
                }
                w.after_fs_change(None, cx);
                w.flash(format!("Moved {name} to Trash"), Tone::Neutral, cx);
            });
        })
        .detach();
    }

    pub fn drop_on(&mut self, d: &DraggedPath, target: PathBuf, cx: &mut Context<Self>) {
        let dir = if target.is_dir() { target } else { target.parent().map(Path::to_path_buf).unwrap_or(target) };
        let src = &d.path;
        if dir.starts_with(src) || src.parent() == Some(dir.as_path()) {
            return;
        }
        let Some(name) = src.file_name() else { return };
        let dest = dir.join(name);
        if dest.exists() {
            self.flash(format!("{} already exists in {}", d.name, self.rel(&dir)), Tone::Err, cx);
            return;
        }
        if let Err(e) = self.move_path_to(src, &dest, cx) {
            self.flash(format!("Could not move: {e}"), Tone::Err, cx);
        }
        if let Some(t) = self.tree.as_mut() {
            t.expanded.insert(dir);
        }
        cx.notify();
    }

    pub fn after_fs_change(&mut self, reveal: Option<&Path>, cx: &mut Context<Self>) {
        if let Some(t) = self.tree.as_mut() {
            t.invalidate();
            if let Some(p) = reveal {
                t.reveal(p);
            }
        }
        self.refresh_git(cx);
        if let Some(root) = self.root.clone() {
            cx.spawn(async move |this, cx| {
                let files = cx.background_executor().spawn(async move { list_files(&root, 200_000) }).await;
                let _ = this.update(cx, |w, cx| {
                    w.files = Arc::new(files);
                    cx.notify();
                });
            })
            .detach();
        }
        cx.notify();
    }

    pub fn tree_menu_el(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let m = self.tree_menu.as_ref()?;
        let t = cx.theme().clone();
        let path = m.path.clone();
        let dir = if m.is_dir { path.clone() } else { path.parent().map(Path::to_path_buf).unwrap_or_else(|| path.clone()) };
        let is_root = self.root.as_ref() == Some(&path);
        let rel = self.rel(&path);
        let item = |id: &'static str, icon: &'static str, label: &'static str, keys: &'static str, danger: bool| {
            div()
                .id(id)
                .flex()
                .items_center()
                .gap(px(8.))
                .h(px(26.))
                .px(px(8.))
                .rounded(px(4.))
                .text_size(px(12.5))
                .text_color(if danger { t.err } else { t.tx })
                .hover(|s| s.bg(t.ac).text_color(t.ac_tx))
                .cursor_pointer()
                .child(icon_sized(icon, 14., if danger { t.err } else { t.tx2 }))
                .child(div().flex_1().child(label))
                .child(div().text_size(px(11.)).text_color(t.tx3).child(keys))
        };
        let sep = || div().h(px(1.)).my(px(4.)).bg(t.line);
        let d1 = dir.clone();
        let d2 = dir.clone();
        let d3 = dir.clone();
        let p_ren = path.clone();
        let p_del = path.clone();
        let p_abs = path.clone();
        let p_find = path.clone();
        let p_term = dir.clone();
        let menu = div()
            .id("tree-menu")
            .occlude()
            .w(px(230.))
            .p(px(4.))
            .flex()
            .flex_col()
            .bg(t.bg3)
            .border_1()
            .border_color(t.line2)
            .rounded(px(7.))
            .shadow_lg()
            .on_mouse_down_out(cx.listener(|w, _, _, cx| {
                w.tree_menu = None;
                cx.notify();
            }))
            .child(item("tm-php", "code", "New PHP Class…", "", false).on_click(cx.listener(move |w, _: &ClickEvent, window, cx| {
                w.start_name_prompt(NameKind::NewFile(d1.clone()), window, cx)
            })))
            .child(item("tm-file", "files", "New File…", "", false).on_click(cx.listener(move |w, _: &ClickEvent, window, cx| {
                w.start_name_prompt(NameKind::NewFile(d2.clone()), window, cx);
                if let Some(p) = w.name_prompt.as_ref() {
                    let input = p.input.clone();
                    input.update(cx, |e, cx| e.set_text("", cx));
                }
            })))
            .child(item("tm-folder", "folder", "New Folder…", "", false).on_click(cx.listener(move |w, _: &ClickEvent, window, cx| {
                w.start_name_prompt(NameKind::NewFolder(d3.clone()), window, cx)
            })))
            .when(!is_root, |d| {
                d.child(sep())
                    .child(item("tm-rename", "pencil", "Rename…", "", false).on_click(cx.listener(move |w, _: &ClickEvent, window, cx| {
                        w.start_name_prompt(NameKind::Rename(p_ren.clone()), window, cx)
                    })))
                    .child(item("tm-delete", "trash", "Move to Trash", "⌫", true).on_click(cx.listener(move |w, _: &ClickEvent, window, cx| {
                        w.delete_path(p_del.clone(), window, cx)
                    })))
            })
            .child(sep())
            .child(item("tm-copy", "copy", "Copy Path", "", false).on_click(cx.listener(move |w, _: &ClickEvent, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(p_abs.to_string_lossy().to_string()));
                w.tree_menu = None;
                w.flash("Copied absolute path", Tone::Neutral, cx);
            })))
            .child(item("tm-copyrel", "copy", "Copy Relative Path", "", false).on_click(cx.listener(move |w, _: &ClickEvent, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(rel.clone()));
                w.tree_menu = None;
                w.flash(format!("Copied {rel}"), Tone::Neutral, cx);
            })))
            .child(item("tm-finder", "folder", "Reveal in Finder", "", false).on_click(cx.listener(move |w, _: &ClickEvent, _, cx| {
                cx.reveal_path(&p_find);
                w.tree_menu = None;
                cx.notify();
            })))
            .child(item("tm-term", "terminal", "Open in Terminal", "", false).on_click(cx.listener(move |w, _: &ClickEvent, window, cx| {
                w.tree_menu = None;
                w.new_terminal_at(p_term.clone(), None, window, cx);
            })));
        Some(deferred(anchored().position(m.pos).snap_to_window().child(menu)).with_priority(3).into_any_element())
    }

    pub fn name_prompt_el(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let p = self.name_prompt.as_ref()?;
        let t = cx.theme().clone();
        let (title, place) = match &p.kind {
            NameKind::NewFile(d) => ("New file", self.rel(d)),
            NameKind::NewFolder(d) => ("New folder", self.rel(d)),
            NameKind::Rename(f) => (if f.is_dir() { "Rename folder" } else { "Rename file" }, self.rel(f.parent().unwrap_or(f))),
            NameKind::Symbol(t) => (
                match t.kind {
                    tusk_php::usages::TargetKind::Class => "Rename class",
                    tusk_php::usages::TargetKind::Method => "Rename method",
                    tusk_php::usages::TargetKind::Function => "Rename function",
                    tusk_php::usages::TargetKind::Property => "Rename property",
                    tusk_php::usages::TargetKind::Constant => "Rename constant",
                    tusk_php::usages::TargetKind::Variable => "Rename variable",
                },
                t.label(),
            ),
        };
        let place = if place.is_empty() { self.name.clone() } else { place };
        let hint = match &p.kind {
            NameKind::NewFile(_) => "Use / to create subfolders · .php files get a namespace and class",
            NameKind::Symbol(t) if t.kind == tusk_php::usages::TargetKind::Class => "Updates every reference in the project; the file is renamed too when it matches",
            NameKind::Symbol(t) if t.is_local() => "Renames the variable in this function",
            NameKind::Symbol(_) => "Updates every resolved reference in the project · dynamic calls are listed in Usages",
            NameKind::Rename(f) if f.extension().is_some_and(|e| e == "php") => "The class inside is renamed too when it matches the file name",
            _ => "Enter to confirm · Esc to cancel",
        };
        Some(
            div()
                .id("name-scrim")
                .absolute()
                .inset_0()
                .bg(t.scrim)
                .flex()
                .justify_center()
                .items_start()
                .pt(relative(0.16))
                .on_click(cx.listener(|w, _: &ClickEvent, window, cx| {
                    w.name_prompt = None;
                    w.focus_active_editor(window, cx);
                    cx.notify();
                }))
                .child(
                    div()
                        .id("name-box")
                        .on_click(|_, _, cx| cx.stop_propagation())
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .w(px(440.))
                        .h_auto()
                        .flex()
                        .flex_col()
                        .gap(px(8.))
                        .p(px(12.))
                        .bg(t.bg2)
                        .border_1()
                        .border_color(t.line2)
                        .rounded(px(9.))
                        .shadow_lg()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .text_size(px(12.))
                                .child(div().font_weight(gpui::FontWeight::SEMIBOLD).text_color(t.tx).child(title))
                                .child(div().text_color(t.tx3).child("in"))
                                .child(div().font_family(MONO_FONT).text_size(px(11.5)).text_color(t.tx2).child(place)),
                        )
                        .child(
                            div()
                                .h(px(30.))
                                .px(px(8.))
                                .flex()
                                .items_center()
                                .rounded(px(5.))
                                .bg(t.bg)
                                .border_1()
                                .border_color(if p.error.is_some() { t.err } else { t.ac })
                                .child(p.input.clone()),
                        )
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(if p.error.is_some() { t.err } else { t.tx3 })
                                .child(p.error.clone().unwrap_or_else(|| hint.to_string())),
                        ),
                )
                .into_any_element(),
        )
    }
}

fn same_file_ignoring_case(a: &Path, b: &Path) -> bool {
    a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
}

fn walk_php(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else {
                out.push(p);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remaps_nested() {
        assert_eq!(remap(Path::new("/a/b/c.php"), Path::new("/a/b"), Path::new("/a/x")), Some(PathBuf::from("/a/x/c.php")));
        assert_eq!(remap(Path::new("/a/b"), Path::new("/a/b"), Path::new("/a/x")), Some(PathBuf::from("/a/x")));
        assert_eq!(remap(Path::new("/a/bc"), Path::new("/a/b"), Path::new("/a/x")), None);
    }

    #[test]
    fn renames_class_declaration() {
        let src = "<?php\n\nnamespace App;\n\nfinal class OrderService extends Base\n{\n    // OrderService\n}\n";
        let out = rename_class(src, "OrderService", "CheckoutService").unwrap();
        assert!(out.contains("final class CheckoutService extends Base"));
        assert!(out.contains("// OrderService"));
        assert!(rename_class(src, "Missing", "X").is_none());
    }

    #[test]
    fn validates_names() {
        assert!(validate_name("Foo.php").is_ok());
        assert!(validate_name("sub/Foo.php").is_ok());
        assert!(validate_name("").is_err());
        assert!(validate_name("../x").is_err());
        assert!(validate_name("/abs").is_err());
    }
}
