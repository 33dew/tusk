use std::path::{Path, PathBuf};

use gpui::{Context, Window};

use super::Workspace;
use crate::laravel_nav::{Kind, Target, resolve};
use crate::ui::Tone;

fn route_in_files(root: &Path, name: &str) -> Option<(PathBuf, usize)> {
    let pats = [format!("name('{name}')"), format!("name(\"{name}\")")];
    let mut stack = vec![root.join("routes")];
    while let Some(dir) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if p.extension().is_some_and(|x| x == "php")
                && let Ok(src) = std::fs::read_to_string(&p)
                && let Some(line) = src.lines().position(|l| pats.iter().any(|pt| l.contains(pt.as_str())))
            {
                return Some((p, line));
            }
        }
    }
    None
}

impl Workspace {
    fn open_at_line(&mut self, path: PathBuf, line: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.push_history(cx);
        if let Some(i) = self.open_file(path, true, window, cx) {
            let ed = self.tabs[i].editor.clone();
            ed.update(cx, |e, cx| e.go_to_line(line, 0, cx));
        }
    }

    pub(super) fn laravel_goto(&mut self, kind: &Kind, value: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.root.clone() else { return };
        match resolve(&root, kind, value) {
            Some(Target::File(p, line)) => self.open_at_line(p, line, window, cx),
            Some(Target::Route(name)) => {
                if let Some((p, line)) = route_in_files(&root, &name) {
                    self.open_at_line(p, line, window, cx);
                    return;
                }
                self.flash(format!("Resolving route {name}…"), Tone::Neutral, cx);
                let r = root.clone();
                cx.spawn_in(window, async move |w, cx| {
                    let res = cx.background_executor().spawn(async move { crate::laravel::artisan(&r, "route:list --json").and_then(|s| crate::laravel::parse_routes(&s)) }).await;
                    w.update_in(cx, |w, window, cx| match res.ok().and_then(|rs| rs.into_iter().find(|x| x.name.as_deref() == Some(name.as_str()))) {
                        Some(route) => {
                            w.push_history(cx);
                            w.open_route_action(&route.action, route.path.as_deref(), window, cx);
                        }
                        None => w.flash(format!("Route {name} not found"), Tone::Warn, cx),
                    })
                    .ok();
                })
                .detach();
            }
            None => {
                let what = match kind {
                    Kind::View => "View",
                    Kind::Component => "Component",
                    Kind::Config => "Config file",
                    Kind::Trans => "Translation",
                    Kind::Env => "Env variable",
                    Kind::Route => "Route",
                };
                self.flash(format!("{what} '{value}' not found"), Tone::Warn, cx);
            }
        }
    }
}
