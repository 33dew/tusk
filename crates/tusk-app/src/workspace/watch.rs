use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc;
use std::time::Duration;

use gpui::Context;
use notify::{EventKind, RecursiveMode, Watcher};

use super::Workspace;
use crate::project::list_files;
use crate::tasks::TasksView;

const IGNORED: &[&str] = &["/.git/", "/node_modules/", "/vendor/", "/storage/", "/.idea/", "/.tusk/", "/bootstrap/cache/", "/.phpunit.cache/", "/target/"];

pub fn ignored(root: &Path, p: &Path) -> bool {
    let Ok(rel) = p.strip_prefix(root) else { return true };
    let s = format!("/{}/", rel.to_string_lossy());
    IGNORED.iter().any(|i| s.contains(i)) || rel.file_name().is_some_and(|n| n == ".DS_Store")
}

impl Workspace {
    pub(super) fn start_watcher(&mut self, root: PathBuf, cx: &mut Context<Self>) {
        self.watcher = None;
        let (tx, rx) = mpsc::channel::<(PathBuf, bool)>();
        let r2 = root.clone();
        let watcher = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
            let Ok(ev) = res else { return };
            let structural = matches!(ev.kind, EventKind::Create(_) | EventKind::Remove(_) | EventKind::Modify(notify::event::ModifyKind::Name(_)));
            if matches!(ev.kind, EventKind::Access(_)) {
                return;
            }
            for p in ev.paths {
                if !ignored(&r2, &p) {
                    let _ = tx.send((p, structural));
                }
            }
        });
        let Ok(mut watcher) = watcher else { return };
        if watcher.watch(&root, RecursiveMode::Recursive).is_err() {
            return;
        }
        self.watcher = Some(watcher);
        let rx = Arc::new(std::sync::Mutex::new(rx));
        self.watch_task = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(300)).await;
                let batch: Vec<(PathBuf, bool)> = {
                    let Ok(r) = rx.lock() else { break };
                    r.try_iter().collect()
                };
                if batch.is_empty() {
                    continue;
                }
                if this.update(cx, |w, cx| w.on_fs_changes(batch, cx)).is_err() {
                    break;
                }
            }
        }));
    }

    fn on_fs_changes(&mut self, batch: Vec<(PathBuf, bool)>, cx: &mut Context<Self>) {
        let Some(root) = self.root.clone() else { return };
        let mut paths: HashSet<PathBuf> = HashSet::new();
        let mut structural = false;
        for (p, s) in batch {
            structural |= s;
            paths.insert(p);
        }
        for t in self.all_tabs() {
            if !paths.contains(&t.path) || t.editor.read(cx).is_dirty() {
                continue;
            }
            if let Ok(disk) = std::fs::read_to_string(&t.path) {
                let cur = t.editor.read(cx).text();
                if cur.as_str() != disk.replace("\r\n", "\n").as_str() && *cur != disk {
                    t.editor.update(cx, |e, cx| e.reload_from_disk(&disk, cx));
                }
            }
        }
        if let Ok(mut g) = self.index.write() {
            for p in &paths {
                if p.extension().is_none_or(|e| e != "php") {
                    continue;
                }
                match std::fs::read_to_string(p) {
                    Ok(src) => g.update_file(p.clone(), tusk_php::index::extract(&src, Arc::new(p.clone()), false)),
                    Err(_) => g.remove_file(p),
                }
            }
        }
        if paths.iter().any(|p| TasksView::is_task_file(p))
            && let Some(tv) = self.tasks_view.as_ref().map(|v| v.0.clone())
        {
            tv.update(cx, |v, cx| v.reload(cx));
        }
        if structural {
            if let Some(t) = self.tree.as_mut() {
                t.invalidate();
            }
            let r = root.clone();
            cx.spawn(async move |this, cx| {
                let files = cx.background_executor().spawn(async move { list_files(&r, 200_000) }).await;
                let _ = this.update(cx, |w, cx| {
                    w.files = Arc::new(files);
                    cx.notify();
                });
            })
            .detach();
        }
        self.refresh_git(cx);
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ignores_vendor_and_git() {
        let root = Path::new("/p");
        assert!(ignored(root, Path::new("/p/vendor/a/b.php")));
        assert!(ignored(root, Path::new("/p/.git/index")));
        assert!(ignored(root, Path::new("/p/storage/logs/x.log")));
        assert!(!ignored(root, Path::new("/p/app/Models/User.php")));
        assert!(!ignored(root, Path::new("/p/composer.json")));
    }
}
