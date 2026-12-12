use gpui::{Context, Entity, Window};

use super::{Tab, Workspace};
use crate::editor::Editor;

pub struct Pane {
    pub tabs: Vec<Tab>,
    pub active: Option<usize>,
}

impl Workspace {
    pub fn all_tabs(&self) -> impl Iterator<Item = &Tab> {
        self.tabs.iter().chain(self.other.iter().flat_map(|p| p.tabs.iter()))
    }

    pub fn split_right(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self.active.and_then(|i| self.tabs.get(i)).map(|t| t.path.clone()) else { return };
        if self.other.is_some() {
            let target_left = !self.focus_left;
            self.focus_pane(target_left, window, cx);
            self.open_file(path, true, window, cx);
            return;
        }
        let head = self.active_editor().map(|e| e.read(cx).selection().head);
        let tabs = std::mem::take(&mut self.tabs);
        self.other = Some(Pane { tabs, active: self.active.take() });
        self.focus_left = false;
        if let Some(i) = self.open_file(path, true, window, cx)
            && let Some(h) = head
        {
            let ed = self.tabs[i].editor.clone();
            ed.update(cx, |e, cx| e.select_range(h..h, cx));
        }
        cx.notify();
    }

    pub fn focus_pane(&mut self, left: bool, window: &mut Window, cx: &mut Context<Self>) {
        if left == self.focus_left {
            return;
        }
        let Some(o) = self.other.as_mut() else { return };
        std::mem::swap(&mut self.tabs, &mut o.tabs);
        std::mem::swap(&mut self.active, &mut o.active);
        self.focus_left = left;
        self.tool = None;
        if let Some(e) = self.active_editor().cloned() {
            let fh = e.read(cx).focus.clone();
            if !fh.contains_focused(window, cx) {
                window.focus(&fh, cx);
            }
        }
        cx.notify();
    }

    pub fn focus_other_pane(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.other.is_some() {
            let l = !self.focus_left;
            self.focus_pane(l, window, cx);
        }
    }

    pub fn close_split(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(o) = self.other.take() else { return };
        let keep_path = self.active.and_then(|i| self.tabs.get(i)).map(|t| t.path.clone());
        let mut merged = o.tabs;
        for t in std::mem::take(&mut self.tabs) {
            if let Some(existing) = merged.iter().find(|m| m.path == t.path) {
                if t.editor.read(cx).is_dirty() && !existing.editor.read(cx).is_dirty() {
                    let text = t.editor.read(cx).text();
                    existing.editor.update(cx, |e, cx| e.sync_text(&text, cx));
                }
                continue;
            }
            merged.push(t);
        }
        self.tabs = merged;
        self.focus_left = true;
        self.active = keep_path.and_then(|p| self.tabs.iter().position(|t| t.path == p)).or(o.active);
        match self.active {
            Some(a) => self.activate(a, window, cx),
            None => window.focus(&self.focus, cx),
        }
        cx.notify();
    }

    pub(super) fn collapse_empty_pane(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tabs.is_empty()
            && let Some(o) = self.other.take()
        {
            self.tabs = o.tabs;
            self.active = o.active;
            self.focus_left = true;
            match self.active {
                Some(a) => self.activate(a, window, cx),
                None => window.focus(&self.focus, cx),
            }
        } else if self.other.as_ref().is_some_and(|o| o.tabs.is_empty()) {
            self.other = None;
            self.focus_left = true;
        }
    }

    pub(super) fn sync_twins(&mut self, ed: &Entity<Editor>, saved: bool, cx: &mut Context<Self>) {
        if self.other.is_none() {
            return;
        }
        let Some(path) = ed.read(cx).path.clone() else { return };
        let twins: Vec<Entity<Editor>> = self.all_tabs().filter(|t| t.path == path && t.editor != *ed).map(|t| t.editor.clone()).collect();
        if twins.is_empty() {
            return;
        }
        let text = ed.read(cx).text();
        for tw in twins {
            tw.update(cx, |e, cx| {
                if saved {
                    e.reload_from_disk(&text, cx);
                } else if *e.text() != *text {
                    e.sync_text(&text, cx);
                }
            });
        }
    }
}
