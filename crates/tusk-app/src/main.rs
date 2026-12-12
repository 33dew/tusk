mod actions;
mod analysis;
mod assets;
mod db;
mod debugger;
mod editor;
mod env_editor;
mod laravel;
mod laravel_nav;
mod keymap;
mod models;
mod palette;
mod path_complete;
mod project;
mod runtime;
mod settings;
mod tasks;
mod terminal;
mod testing;
mod theme;
mod tinker;
mod ui;
mod workspace;

use gpui::{App, AppContext, Bounds, Menu, MenuItem, TitlebarOptions, WindowBounds, WindowOptions, point, px, size};
use gpui_platform::application;

pub fn open_window(open: Option<std::path::PathBuf>, cx: &mut App) {
    let offset = px(28. * (cx.windows().len() % 8) as f32);
    let mut bounds = Bounds::centered(None, size(px(1440.), px(900.)), cx);
    bounds.origin.x += offset;
    bounds.origin.y += offset;
    if let Some(p) = &open
        && let Some(h) = cx.windows().into_iter().find_map(|w| w.downcast::<workspace::Workspace>().filter(|h| h.read(cx).ok().and_then(|ws| ws.root.clone()).as_ref() == Some(p)))
    {
        let _ = h.update(cx, |_, window, _| window.activate_window());
        return;
    }
    if let Some(p) = &open
        && let Some(h) = cx.windows().into_iter().find_map(|w| w.downcast::<workspace::Workspace>().filter(|h| h.read(cx).ok().is_some_and(|ws| ws.root.is_none())))
    {
        let p = p.clone();
        let _ = h.update(cx, |ws, window, cx| {
            ws.open_project(p, window, cx);
            window.activate_window();
        });
        return;
    }
    cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions { title: Some("Tusk".into()), appears_transparent: true, traffic_light_position: Some(point(px(14.), px(13.))) }),
            window_min_size: Some(size(px(720.), px(480.))),
            ..Default::default()
        },
        move |window, cx| cx.new(|cx| workspace::Workspace::new(open, window, cx)),
    )
    .detach();
}

fn open_paths(urls: Vec<String>, cx: &mut App) {
    for u in urls {
        let p = std::path::PathBuf::from(debugger::uri_path(&u));
        let Ok(p) = std::fs::canonicalize(&p) else { continue };
        if p.is_dir() {
            open_window(Some(p), cx);
        } else if let Some(dir) = p.parent() {
            open_window(Some(dir.to_path_buf()), cx);
        }
    }
}

fn main() {
    let (url_tx, mut url_rx) = futures::channel::mpsc::unbounded::<Vec<String>>();
    let app = application().with_assets(assets::Assets);
    app.on_open_urls(move |urls| {
        let _ = url_tx.unbounded_send(urls);
    });
    app.on_reopen(|cx| {
        if cx.windows().is_empty() {
            open_window(None, cx);
        }
    });
    app.run(move |cx: &mut App| {
        cx.spawn(async move |cx| {
            use futures::StreamExt;
            while let Some(urls) = url_rx.next().await {
                cx.update(|cx| open_paths(urls, cx));
            }
        })
        .detach();
        assets::load_fonts(cx);
        let state = project::AppState::load();
        cx.set_global(state.settings.clone());
        cx.set_global(if state.light { theme::Theme::light() } else { theme::Theme::dark() });
        cx.set_global(state);
        actions::bind_keys(cx);
        cx.observe_global::<settings::Settings>(keymap::apply).detach();
        cx.on_action(|_: &actions::Quit, cx| cx.quit());
        cx.set_menus(vec![
            Menu { name: "Tusk".into(), disabled: false, items: vec![MenuItem::action("Settings…", actions::OpenSettings), MenuItem::separator(), MenuItem::action("Quit Tusk", actions::Quit)] },
            Menu {
                name: "File".into(),
                disabled: false,
                items: vec![
                    MenuItem::action("New Window", actions::NewWindow),
                    MenuItem::action("Open Folder…", actions::OpenFolder),
                    MenuItem::action("Open Folder in New Window…", actions::OpenFolderNewWindow),
                    MenuItem::action("Go to File…", actions::FindFile),
                    MenuItem::separator(),
                    MenuItem::action("Close Tab", actions::CloseTab),
                    MenuItem::action("Close Project", actions::CloseProject),
                ],
            },
            Menu {
                name: "Code".into(),
                disabled: false,
                items: vec![
                    MenuItem::action("Go to Definition", actions::GoToDefinition),
                    MenuItem::action("Go to Implementation", actions::GoToImplementation),
                    MenuItem::separator(),
                    MenuItem::action("Show Quick Fixes", actions::ShowFixes),
                    MenuItem::action("Optimize Imports", actions::OptimizeImports),
                    MenuItem::action("Show Completions", actions::ShowCompletions),
                ],
            },
            Menu {
                name: "View".into(),
                disabled: false,
                items: vec![
                    MenuItem::action("Search Everywhere", actions::SearchEverywhere),
                    MenuItem::action("Find in Files", actions::FindInFiles),
                    MenuItem::separator(),
                    MenuItem::action("Explorer", actions::ShowExplorer),
                    MenuItem::action("Git", actions::ShowGit),
                    MenuItem::action("Problems", actions::ShowProblems),
                    MenuItem::separator(),
                    MenuItem::action("Split Editor Right", actions::SplitRight),
                    MenuItem::action("Focus Other Editor Pane", actions::FocusOtherPane),
                    MenuItem::action("Close Split", actions::CloseSplit),
                    MenuItem::separator(),
                    MenuItem::action("Tasks (Makefile, scripts)", actions::ToggleTasks),
                    MenuItem::action("Tests", actions::ShowTests),
                    MenuItem::action("Code Quality", actions::ShowQuality),
                    MenuItem::action("Laravel Routes", actions::ShowRoutes),
                    MenuItem::action("Artisan Commands", actions::ShowArtisan),
                    MenuItem::action("Eloquent Models", actions::ShowModels),
                    MenuItem::action("Tinker", actions::ShowTinker),
                    MenuItem::action("Environment (.env)", actions::ShowEnv),
                    MenuItem::action("Database", actions::ShowDatabase),
                    MenuItem::separator(),
                    MenuItem::action("Debugger", actions::ShowDebugger),
                    MenuItem::action("Start/Stop Listening for Xdebug", actions::ToggleDebugListen),
                    MenuItem::action("Toggle Breakpoint", actions::ToggleBreakpoint),
                    MenuItem::separator(),
                    MenuItem::action("Toggle Theme", actions::ToggleTheme),
                ],
            },
        ]);
        let open = std::env::args().nth(1).map(std::path::PathBuf::from).and_then(|p| std::fs::canonicalize(p).ok()).filter(|p| p.is_dir());
        if open.is_some() {
            open_window(open, cx);
        } else {
            cx.spawn(async move |cx| {
                cx.background_executor().timer(std::time::Duration::from_millis(300)).await;
                cx.update(|cx| {
                    if cx.windows().is_empty() {
                        open_window(None, cx);
                    }
                });
            })
            .detach();
        }
        cx.on_action(|_: &actions::NewWindow, cx| open_window(None, cx));
        cx.activate(true);
    });
}
