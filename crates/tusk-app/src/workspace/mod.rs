mod debug;
mod fileops;
mod lnav;
mod split;
mod usages;
mod watch;
mod view;

use std::collections::HashSet;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use gpui::{
    App, AppContext, ClipboardItem, Context, Entity, FocusHandle, Focusable, PathPromptOptions, Subscription, Task,
    UniformListScrollHandle, Window,
};
use tusk_git::{Repo, RepoStatus};
use tusk_php::{Index, Location};

use crate::actions::*;
use crate::editor::{Editor, EditorEvent, EditorMode};
use crate::palette::{ActionEntry, Choice, Palette, PaletteEvent, PaletteInit, PaletteMode};
use crate::laravel::{ArtisanView, RoutesView, ToolEvent, is_laravel};
use crate::analysis::{AnalysisView, ExtDiag};
use crate::models::ModelsView;
use crate::tasks::TasksView;
use crate::terminal::{Terminal, TerminalEvent};
use crate::testing::{TestsView, detect_runner};
use crate::project::{AppState, FileTree, update_state, detect_framework, list_files, php_stub, php_version};
use crate::settings::{Settings, SettingsEvent, SettingsView};
use crate::theme::Theme;
use crate::ui::Tone;

pub struct Tab {
    pub editor: Entity<Editor>,
    pub path: PathBuf,
    _sub: Subscription,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Explorer,
    Search,
    Git,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Bottom {
    Terminal,
    Problems,
    History,
    Usages,
    Debug,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tool {
    Routes,
    Artisan,
    Tests,
    Models,
    Quality,
    Tinker,
    Env,
    Db,
}

#[derive(Clone)]
pub struct SearchHit {
    pub path: PathBuf,
    pub rel: String,
    pub line: usize,
    pub range: Range<usize>,
    pub text: String,
    pub hit: Range<usize>,
}

#[derive(Clone)]
pub enum SearchRow {
    File { rel: String, count: usize },
    Hit(usize),
}

pub struct Indexing {
    done: Arc<AtomicUsize>,
    total: Arc<AtomicUsize>,
    started: Instant,
}

pub struct Workspace {
    focus: FocusHandle,
    pub root: Option<PathBuf>,
    pub name: String,
    pub tree: Option<FileTree>,
    pub tree_menu: Option<fileops::TreeMenu>,
    pub name_prompt: Option<fileops::NamePrompt>,
    pub settings_view: Option<(Entity<SettingsView>, Subscription)>,
    pub usages: Option<usages::UsagesState>,
    watcher: Option<notify::RecommendedWatcher>,
    watch_task: Option<Task<()>>,
    pub tree_scroll: UniformListScrollHandle,
    pub files: Arc<Vec<String>>,
    pub tabs: Vec<Tab>,
    pub active: Option<usize>,
    other: Option<split::Pane>,
    focus_left: bool,
    pub index: Arc<RwLock<Index>>,
    pub indexing: Option<Indexing>,
    pub index_summary: Option<String>,
    pub repo: Option<Repo>,
    pub git: RepoStatus,
    pub branches: Vec<String>,
    pub log: Vec<tusk_git::Commit>,
    pub git_busy: Option<&'static str>,
    pub side: Side,
    pub side_open: bool,
    pub bottom: Option<Bottom>,
    pub last_bottom: Bottom,
    pub bottom_h: f32,
    pub resizing_bottom: bool,
    pub side_w: f32,
    pub right_w: f32,
    pub resizing_panel: Option<(bool, f32, f32)>,
    pub terminals: Vec<(Entity<Terminal>, Subscription)>,
    pub active_term: usize,
    pub project_menu: bool,
    pub right_open: bool,
    pub tasks_view: Option<(Entity<TasksView>, Subscription)>,
    pub jb_recent: Vec<PathBuf>,
    pub tool: Option<Tool>,
    pub laravel: bool,
    pub has_tests: bool,
    pub has_quality: bool,
    pub analysis_view: Option<(Entity<AnalysisView>, Subscription)>,
    pub external: std::collections::HashMap<PathBuf, Vec<ExtDiag>>,
    pub models_view: Option<(Entity<ModelsView>, Subscription)>,
    pub tinker_view: Option<(Entity<crate::tinker::TinkerView>, Subscription)>,
    pub env_view: Option<(Entity<crate::env_editor::EnvView>, Subscription)>,
    pub db_view: Option<(Entity<crate::db::DbView>, Subscription)>,
    breakpoints: std::collections::BTreeMap<PathBuf, Vec<usize>>,
    debug: Option<debug::DebugState>,
    pub tests_view: Option<(Entity<TestsView>, Subscription)>,
    pub routes_view: Option<(Entity<RoutesView>, Subscription)>,
    pub artisan_view: Option<(Entity<ArtisanView>, Subscription)>,
    palette: Option<(Entity<Palette>, Subscription)>,
    actions: std::rc::Rc<Vec<ActionEntry>>,
    pub commit_input: Entity<Editor>,
    pub search_input: Entity<Editor>,
    pub search_hits: Vec<SearchHit>,
    pub search_rows: Vec<SearchRow>,
    pub search_scroll: UniformListScrollHandle,
    pub search_running: bool,
    pub search_truncated: bool,
    search_task: Option<Task<()>>,
    pub amend: bool,
    pub status: Option<(String, Tone)>,
    status_task: Option<Task<()>>,
    reindex_task: Option<Task<()>>,
    index_task: Option<Task<()>>,
    history: Vec<(PathBuf, usize)>,
    hist_pos: usize,
    pub framework: Option<String>,
    pub php: Option<String>,
    last_shift: Option<Instant>,
    shift_clean: bool,
    _subs: Vec<Subscription>,
}

impl Focusable for Workspace {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

pub(crate) fn action_list() -> Vec<ActionEntry> {
    vec![
        ActionEntry::new("Open Folder…", "⌘O", OpenFolder),
        ActionEntry::new("Open Folder in New Window…", "", OpenFolderNewWindow),
        ActionEntry::new("New Window", "⌘⇧N", NewWindow),
        ActionEntry::new("Go to File", "⌘P", FindFile),
        ActionEntry::new("Go to Symbol", "⌘⌥O", FindSymbol),
        ActionEntry::new("Go to Line", "⌘L", GoToLine),
        ActionEntry::new("Search Everywhere", "⇧⇧", SearchEverywhere),
        ActionEntry::new("Find in Files", "⌘⇧F", FindInFiles),
        ActionEntry::new("Show Explorer", "⌘1", ShowExplorer),
        ActionEntry::new("Show Git Changes", "⌘9", ShowGit),
        ActionEntry::new("Commit…", "⌘K", Commit),
        ActionEntry::new("Refresh Git Status", "", RefreshGit),
        ActionEntry::new("Show Problems", "⌘6", ShowProblems),
        ActionEntry::new("Show Git History", "", ShowLog),
        ActionEntry::new("Toggle Bottom Panel", "⌘J", ToggleBottomPanel),
        ActionEntry::new("Toggle Terminal", "⌃`", ToggleTerminal),
        ActionEntry::new("New Terminal", "⌃⇧`", NewTerminal),
        ActionEntry::new("Tasks: Makefile & scripts", "⌥⌘T", ToggleTasks),
        ActionEntry::new("Tests", "⌘⇧T", ShowTests),
        ActionEntry::new("Code Quality: PHPStan & Pint", "⌘⇧I", ShowQuality),
        ActionEntry::new("Run Tests in Terminal", "", RunTests),
        ActionEntry::new("Laravel: Routes", "⌘⇧R", ShowRoutes),
        ActionEntry::new("Laravel: Artisan commands", "⌘⌥A", ShowArtisan),
        ActionEntry::new("Laravel: Eloquent models & migrations", "⌘⇧M", ShowModels),
        ActionEntry::new("Laravel: Tinker", "⌘⇧K", ShowTinker),
        ActionEntry::new("Environment: edit .env", "", ShowEnv),
        ActionEntry::new("Database: browse tables & run SQL", "⌘⇧D", ShowDatabase),
        ActionEntry::new("Debug: Start/Stop Listening for Xdebug", "", ToggleDebugListen),
        ActionEntry::new("Debug: Show Debugger", "", ShowDebugger),
        ActionEntry::new("Debug: Toggle Breakpoint", "⌘F8", ToggleBreakpoint),
        ActionEntry::new("Debug: Resume", "F9", DebugResume),
        ActionEntry::new("Debug: Step Over", "F8", DebugStepOver),
        ActionEntry::new("Debug: Step Into", "F7", DebugStepInto),
        ActionEntry::new("Debug: Step Out", "⇧F8", DebugStepOut),
        ActionEntry::new("Debug: Stop", "⌘F2", DebugStop),
        ActionEntry::new("Toggle Sidebar", "⌘\\", ToggleSidebar),
        ActionEntry::new("Toggle Light/Dark Theme", "", ToggleTheme),
        ActionEntry::new("Close Tab", "⌘W", CloseTab),
        ActionEntry::new("Next Tab", "⌃⇥", NextTab),
        ActionEntry::new("Previous Tab", "⌃⇧⇥", PrevTab),
        ActionEntry::new("Navigate Back", "⌘[", NavigateBack),
        ActionEntry::new("Navigate Forward", "⌘]", NavigateForward),
        ActionEntry::new("Reindex Project", "", ReindexProject),
        ActionEntry::new("Close Project", "", CloseProject),
        ActionEntry::new("New PHP file…", "⌘N", NewFile),
        ActionEntry::new("Rename File…", "", RenameFile),
        ActionEntry::new("Find Usages", "⌥F7", FindUsages),
        ActionEntry::new("Rename Symbol…", "⇧F6", RenameSymbol),
        ActionEntry::new("Split Editor Right", "⌥⌘\\", SplitRight),
        ActionEntry::new("Focus Other Editor Pane", "⌃⌥⇥", FocusOtherPane),
        ActionEntry::new("Close Split", "", CloseSplit),
        ActionEntry::new("Settings…", "⌘,", OpenSettings),
        ActionEntry::new("Increase Font Size", "⌘⌥+", IncreaseFontSize),
        ActionEntry::new("Decrease Font Size", "⌘⌥−", DecreaseFontSize),
        ActionEntry::new("Reset Font Size", "⌘0", ResetFontSize),
        ActionEntry::new("Copy relative path", "", CopyPath),
        ActionEntry::new("Quit Tusk", "⌘Q", Quit),
    ]
}

impl Workspace {
    pub fn new(open: Option<PathBuf>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let commit_input = cx.new(|cx| {
            let mut e = Editor::new(EditorMode::MultiLine { min_rows: 3, max_rows: 10 }, cx);
            e.placeholder = "Commit message (⌘↵ to commit)".into();
            e
        });
        let search_input = cx.new(|cx| Editor::single_line("Search in project", cx));
        let mut subs = Vec::new();
        subs.push(cx.subscribe_in(&search_input, window, |this, _, ev: &EditorEvent, _, cx| match ev {
            EditorEvent::Submit => this.run_search(cx),
            EditorEvent::Edited => this.schedule_search(cx),
            _ => {}
        }));
        subs.push(cx.subscribe_in(&commit_input, window, |this, _, ev: &EditorEvent, window, cx| {
            if let EditorEvent::Submit = ev {
                this.do_commit(window, cx);
            }
        }));
        subs.push(cx.observe_global::<Settings>(|_, cx| {
            let s = cx.global::<Settings>().clone();
            if cx.global::<AppState>().settings != s {
                update_state(cx, |st| st.settings = s);
            }
            cx.notify();
        }));
        subs.push(cx.on_release(|w, cx| w.save_session(cx)));
        subs.push(cx.on_app_quit(|w, cx| {
            w.save_session(cx);
            async {}
        }));
        subs.push(cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active() {
                this.refresh_git(cx);
                this.reload_changed_files(cx);
            }
        }));
        let state = cx.global::<AppState>();
        let dims = (state.side_w.unwrap_or(280.), state.right_w.unwrap_or(290.), state.bottom_h.unwrap_or(260.));
        let mut ws = Self {
            focus: cx.focus_handle(),
            root: None,
            name: String::new(),
            tree: None,
            tree_menu: None,
            name_prompt: None,
            settings_view: None,
            usages: None,
            watcher: None,
            watch_task: None,
            tree_scroll: UniformListScrollHandle::new(),
            files: Arc::new(Vec::new()),
            tabs: Vec::new(),
            active: None,
            other: None,
            focus_left: true,
            index: Arc::new(RwLock::new(Index::new())),
            indexing: None,
            index_summary: None,
            repo: None,
            git: RepoStatus::default(),
            branches: Vec::new(),
            log: Vec::new(),
            git_busy: None,
            side: Side::Explorer,
            side_open: true,
            bottom: None,
            last_bottom: Bottom::Terminal,
            bottom_h: dims.2,
            resizing_bottom: false,
            side_w: dims.0,
            right_w: dims.1,
            resizing_panel: None,
            terminals: Vec::new(),
            active_term: 0,
            project_menu: false,
            right_open: false,
            tasks_view: None,
            jb_recent: Vec::new(),
            tool: None,
            laravel: false,
            has_tests: false,
            has_quality: false,
            analysis_view: None,
            external: std::collections::HashMap::new(),
            models_view: None,
            tinker_view: None,
            env_view: None,
            db_view: None,
            breakpoints: Default::default(),
            debug: None,
            tests_view: None,
            routes_view: None,
            artisan_view: None,
            palette: None,
            actions: std::rc::Rc::new(action_list()),
            commit_input,
            search_input,
            search_hits: Vec::new(),
            search_rows: Vec::new(),
            search_scroll: UniformListScrollHandle::new(),
            search_running: false,
            search_truncated: false,
            search_task: None,
            amend: false,
            status: None,
            status_task: None,
            reindex_task: None,
            index_task: None,
            history: Vec::new(),
            hist_pos: 0,
            framework: None,
            php: None,
            last_shift: None,
            shift_clean: false,
            _subs: subs,
        };
        if let Some(p) = open {
            ws.open_project(p, window, cx);
        }
        ws
    }

    pub fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.settings_view.is_none() {
            let v = cx.new(SettingsView::new);
            let sub = cx.subscribe_in(&v, window, |w, _, ev: &SettingsEvent, window, cx| match ev {
                SettingsEvent::Changed(s) => cx.set_global(s.clone()),
                SettingsEvent::ToggleTheme => w.toggle_theme(cx),
                SettingsEvent::Close => w.close_settings(window, cx),
            });
            self.settings_view = Some((v, sub));
        }
        if let Some((v, _)) = &self.settings_view {
            let f = v.focus_handle(cx);
            window.focus(&f, cx);
        }
        cx.notify();
    }

    pub fn close_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.settings_view.take().is_some() {
            self.focus_active_editor(window, cx);
            cx.notify();
        }
    }

    fn bump_font(&mut self, delta: f32, cx: &mut Context<Self>) {
        let mut s = cx.global::<Settings>().clone();
        s.font_size = if delta == 0. { Settings::default().font_size } else { (s.font_size + delta).clamp(9., 28.) };
        let size = s.font_size;
        cx.set_global(s);
        if let Some((v, _)) = &self.settings_view {
            v.update(cx, |v, cx| {
                v.settings.font_size = size;
                cx.notify();
            });
        }
        self.flash(format!("Editor font size {size:.0}px"), Tone::Neutral, cx);
    }

    pub fn set_bottom(&mut self, b: Option<Bottom>) {
        if let Some(b) = b {
            self.last_bottom = b;
        }
        self.bottom = b;
    }

    pub fn toggle_bottom(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.bottom.is_some() {
            self.bottom = None;
            self.focus_active_editor(window, cx);
        } else if self.last_bottom == Bottom::Terminal {
            self.show_terminal(window, cx);
        } else {
            self.bottom = Some(self.last_bottom);
        }
        cx.notify();
    }

    pub fn focus_active_editor(&self, window: &mut Window, cx: &mut Context<Self>) {
        match self.active_editor() {
            Some(e) => {
                let f = e.read(cx).focus.clone();
                window.focus(&f, cx);
            }
            None => window.focus(&self.focus, cx),
        }
    }

    pub fn toggle_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let term_focused = self.terminals.get(self.active_term).is_some_and(|(t, _)| t.read(cx).focus.is_focused(window));
        if self.bottom == Some(Bottom::Terminal) && term_focused {
            self.bottom = None;
            self.focus_active_editor(window, cx);
            cx.notify();
        } else {
            self.show_terminal(window, cx);
        }
    }

    pub fn show_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.root.is_none() {
            return;
        }
        if self.terminals.is_empty() {
            self.new_terminal(None, window, cx);
            return;
        }
        self.set_bottom(Some(Bottom::Terminal));
        self.focus_terminal(window, cx);
        cx.notify();
    }

    pub fn focus_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.active_term = self.active_term.min(self.terminals.len().saturating_sub(1));
        if let Some((t, _)) = self.terminals.get(self.active_term) {
            let f = t.read(cx).focus.clone();
            window.focus(&f, cx);
        }
    }

    pub fn new_terminal(&mut self, command: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.root.clone() else { return };
        self.new_terminal_at(root, command, window, cx);
    }

    pub fn new_terminal_at(&mut self, root: PathBuf, command: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let spawned = match Terminal::spawn(root, command) {
            Ok(s) => s,
            Err(e) => {
                self.flash(format!("Could not start terminal: {e}"), Tone::Err, cx);
                return;
            }
        };
        let term = cx.new(|cx| Terminal::new(spawned, cx));
        let sub = cx.subscribe_in(&term, window, |w, t, ev: &TerminalEvent, window, cx| match ev {
            TerminalEvent::Exited => {
                w.sync_running(cx);
                let plain = t.read(cx).command.is_none();
                if plain && let Some(i) = w.terminals.iter().position(|(x, _)| x == t) {
                    w.close_terminal(i, window, cx);
                }
                cx.notify();
            }
            TerminalEvent::TitleChanged => cx.notify(),
        });
        self.terminals.push((term, sub));
        self.active_term = self.terminals.len() - 1;
        self.set_bottom(Some(Bottom::Terminal));
        self.focus_terminal(window, cx);
        cx.notify();
    }

    pub fn show_tool(&mut self, tool: Tool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.root.clone() else { return };
        if !matches!(tool, Tool::Tests | Tool::Quality | Tool::Env) && !self.laravel {
            self.flash("Not a Laravel project (no artisan file)", Tone::Warn, cx);
            return;
        }
        let focus = match tool {
            Tool::Routes => {
                if self.routes_view.is_none() {
                    let index = self.index.clone();
                    let v = cx.new(|cx| RoutesView::new(root, index, window, cx));
                    let sub = cx.subscribe_in(&v, window, |w, _, ev: &ToolEvent, window, cx| w.on_tool_event(ev, window, cx));
                    self.routes_view = Some((v, sub));
                }
                self.routes_view.as_ref().map(|(v, _)| v.focus_handle(cx))
            }
            Tool::Quality => {
                if self.analysis_view.is_none() {
                    let v = cx.new(|cx| AnalysisView::new(root, window, cx));
                    let sub = cx.subscribe_in(&v, window, |w, _, ev: &ToolEvent, window, cx| w.on_tool_event(ev, window, cx));
                    self.analysis_view = Some((v, sub));
                }
                self.analysis_view.as_ref().map(|(v, _)| v.focus_handle(cx))
            }
            Tool::Models => {
                if self.models_view.is_none() {
                    let v = cx.new(|cx| ModelsView::new(root, window, cx));
                    let sub = cx.subscribe_in(&v, window, |w, _, ev: &ToolEvent, window, cx| w.on_tool_event(ev, window, cx));
                    self.models_view = Some((v, sub));
                }
                self.models_view.as_ref().map(|(v, _)| v.focus_handle(cx))
            }
            Tool::Db => {
                if self.db_view.is_none() {
                    let index = self.index.clone();
                    let v = cx.new(|cx| crate::db::DbView::new(root, index, window, cx));
                    let sub = cx.subscribe_in(&v, window, |w, _, ev: &ToolEvent, window, cx| w.on_tool_event(ev, window, cx));
                    self.db_view = Some((v, sub));
                }
                self.db_view.as_ref().map(|(v, _)| v.focus_handle(cx))
            }
            Tool::Env => {
                if self.env_view.is_none() {
                    let v = cx.new(|cx| crate::env_editor::EnvView::new(root, window, cx));
                    let sub = cx.subscribe_in(&v, window, |w, _, ev: &ToolEvent, window, cx| w.on_tool_event(ev, window, cx));
                    self.env_view = Some((v, sub));
                }
                self.env_view.as_ref().map(|(v, _)| v.focus_handle(cx))
            }
            Tool::Tinker => {
                if self.tinker_view.is_none() {
                    let index = self.index.clone();
                    let v = cx.new(|cx| crate::tinker::TinkerView::new(root, index, window, cx));
                    let sub = cx.subscribe_in(&v, window, |w, _, ev: &ToolEvent, window, cx| w.on_tool_event(ev, window, cx));
                    self.tinker_view = Some((v, sub));
                }
                self.tinker_view.as_ref().map(|(v, _)| v.focus_handle(cx))
            }
            Tool::Tests => {
                if self.tests_view.is_none() {
                    let v = cx.new(|cx| TestsView::new(root, window, cx));
                    let sub = cx.subscribe_in(&v, window, |w, _, ev: &ToolEvent, window, cx| w.on_tool_event(ev, window, cx));
                    self.tests_view = Some((v, sub));
                }
                self.tests_view.as_ref().map(|(v, _)| v.focus_handle(cx))
            }
            Tool::Artisan => {
                if self.artisan_view.is_none() {
                    let v = cx.new(|cx| ArtisanView::new(root, window, cx));
                    let sub = cx.subscribe_in(&v, window, |w, _, ev: &ToolEvent, window, cx| w.on_tool_event(ev, window, cx));
                    self.artisan_view = Some((v, sub));
                }
                self.artisan_view.as_ref().map(|(v, _)| v.focus_handle(cx))
            }
        };
        self.tool = Some(tool);
        if let Some(f) = focus {
            window.focus(&f, cx);
        }
        cx.notify();
    }

    pub fn toggle_tool(&mut self, tool: Tool, window: &mut Window, cx: &mut Context<Self>) {
        if self.tool == Some(tool) {
            self.close_tool(window, cx);
        } else {
            self.show_tool(tool, window, cx);
        }
    }

    pub fn forget_recent(&mut self, p: &Path, cx: &mut Context<Self>) {
        update_state(cx, |s| s.recent.retain(|r| r != p));
        cx.notify();
    }

    pub fn toggle_tasks(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.root.clone() else { return };
        if self.tasks_view.is_none() {
            let v = cx.new(|cx| TasksView::new(root, window, cx));
            let sub = cx.subscribe_in(&v, window, |w, _, ev: &ToolEvent, window, cx| w.on_tool_event(ev, window, cx));
            self.tasks_view = Some((v, sub));
            self.sync_running(cx);
        }
        self.right_open = !self.right_open;
        if self.right_open {
            if let Some(f) = self.tasks_view.as_ref().map(|(v, _)| v.focus_handle(cx)) {
                window.focus(&f, cx);
            }
        } else {
            self.focus_active_editor(window, cx);
        }
        cx.notify();
    }

    pub fn sync_running(&mut self, cx: &mut Context<Self>) {
        let Some(tv) = self.tasks_view.as_ref().map(|v| v.0.clone()) else { return };
        let running: HashSet<String> = self.terminals.iter().filter_map(|(t, _)| {
            let t = t.read(cx);
            if t.exited.is_none() { t.command.clone() } else { None }
        }).collect();
        tv.update(cx, |v, cx| {
            v.running = running;
            cx.notify();
        });
    }

    pub fn close_tool(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.tool = None;
        self.focus_active_editor(window, cx);
        cx.notify();
    }

    fn on_tool_event(&mut self, ev: &ToolEvent, window: &mut Window, cx: &mut Context<Self>) {
        match ev {
            ToolEvent::OpenAction { action, path } => self.open_route_action(action, path.as_deref(), window, cx),
            ToolEvent::OpenFile(p) => {
                self.open_file(p.clone(), true, window, cx);
            }
            ToolEvent::Run(cmd) => {
                let stale: Vec<usize> = self.terminals.iter().enumerate().filter(|(_, (t, _))| {
                    let t = t.read(cx);
                    t.command.as_ref() == Some(cmd) && t.exited.is_some()
                }).map(|(i, _)| i).collect();
                for i in stale.into_iter().rev() {
                    let _ = self.terminals.remove(i);
                }
                self.active_term = self.active_term.min(self.terminals.len().saturating_sub(1));
                self.new_terminal(Some(cmd.clone()), window, cx);
                self.sync_running(cx);
            }
            ToolEvent::Status(s) => self.flash(s.clone(), Tone::Ok, cx),
            ToolEvent::Alert(s) => self.flash(s.clone(), Tone::Err, cx),
            ToolEvent::Diagnostics(items) => {
                for (p, d) in items {
                    if d.is_empty() {
                        self.external.remove(p);
                    } else {
                        self.external.insert(p.clone(), d.clone());
                    }
                    if let Some(tab) = self.all_tabs().find(|t| &t.path == p) {
                        let d = d.clone();
                        tab.editor.update(cx, |e, cx| e.set_external(d, cx));
                    }
                }
                cx.notify();
            }
            ToolEvent::FilesChanged => self.reload_changed_files(cx),
        }
    }

    fn open_route_action(&mut self, action: &str, path: Option<&str>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.root.clone() else { return };
        if action != "Closure" {
            let (class, method) = action.split_once('@').unwrap_or((action, "__invoke"));
            let loc = self.index.read().ok().and_then(|idx| {
                idx.member(class, method, &[tusk_php::SymbolKind::Method])
                    .or_else(|| idx.class(class))
                    .map(|s| Location { path: s.path.as_ref().clone(), range: s.range.clone(), line: s.line })
            });
            if let Some(loc) = loc {
                self.open_location(loc, window, cx);
                return;
            }
        }
        if let Some(p) = path {
            let (file, line) = match p.rsplit_once(':') {
                Some((f, l)) if l.chars().all(|c| c.is_ascii_digit()) => (f, l.parse::<usize>().unwrap_or(1)),
                _ => (p, 1),
            };
            if let Some(i) = self.open_file(root.join(file), true, window, cx) {
                let ed = self.tabs[i].editor.clone();
                ed.update(cx, |e, cx| e.go_to_line(line.saturating_sub(1), 0, cx));
            }
            return;
        }
        self.flash(format!("Could not find {action} in the index"), Tone::Warn, cx);
    }

    pub fn run_tests(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.root.clone() else { return };
        let cmd = if root.join("vendor/bin/pest").exists() {
            "vendor/bin/pest"
        } else if root.join("artisan").exists() {
            "php artisan test"
        } else {
            "vendor/bin/phpunit"
        };
        self.new_terminal(Some(cmd.to_string()), window, cx);
    }

    pub fn close_terminal(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        if i >= self.terminals.len() {
            return;
        }
        let _ = self.terminals.remove(i);
        if self.terminals.is_empty() {
            self.bottom = None;
            self.focus_active_editor(window, cx);
        } else {
            if self.active_term >= i && self.active_term > 0 {
                self.active_term -= 1;
            }
            if self.bottom == Some(Bottom::Terminal) {
                self.focus_terminal(window, cx);
            }
        }
        cx.notify();
    }

    pub fn flash(&mut self, msg: impl Into<String>, tone: Tone, cx: &mut Context<Self>) {
        self.status = Some((msg.into(), tone));
        self.status_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(6)).await;
            let _ = this.update(cx, |w, cx| {
                w.status = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub fn active_editor(&self) -> Option<&Entity<Editor>> {
        self.active.and_then(|i| self.tabs.get(i)).map(|t| &t.editor)
    }

    pub fn rel(&self, path: &Path) -> String {
        match &self.root {
            Some(r) => path.strip_prefix(r).map(|p| p.to_string_lossy().to_string()).unwrap_or_else(|_| path.to_string_lossy().to_string()),
            None => path.to_string_lossy().to_string(),
        }
    }

    fn git_rel(&self, path: &Path) -> Option<String> {
        let repo = self.repo.as_ref()?;
        let root = repo.root();
        path.strip_prefix(root).ok().map(|p| p.to_string_lossy().to_string()).or_else(|| repo.relative(path))
    }

    pub fn open_project(&mut self, root: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let root = root.canonicalize().unwrap_or(root);
        if !root.is_dir() {
            self.flash(format!("Not a folder: {}", root.display()), Tone::Err, cx);
            return;
        }
        if let Some(old) = self.root.clone() {
            self.remember_open_files(&old, cx);
        }
        self.tabs.clear();
        self.other = None;
        self.focus_left = true;
        self.terminals.clear();
        self.active_term = 0;
        self.active = None;
        self.tool = None;
        self.routes_view = None;
        self.artisan_view = None;
        self.laravel = is_laravel(&root);
        self.has_tests = detect_runner(&root).is_some();
        self.tasks_view = None;
        self.has_quality = AnalysisView::available(&root);
        self.analysis_view = None;
        self.external.clear();
        self.models_view = None;
        self.tinker_view = None;
        self.env_view = None;
        self.db_view = None;
        self.debug = None;
        self.breakpoints.clear();
        self.tests_view = None;
        self.history.clear();
        self.hist_pos = 0;
        self.search_hits.clear();
        self.search_rows.clear();
        self.name = root.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| root.to_string_lossy().to_string());
        self.tree = Some(FileTree::new(root.clone()));
        self.root = Some(root.clone());
        update_state(cx, |s| s.touch_recent(&root));
        self.start_watcher(root.clone(), cx);
        self.framework = detect_framework(&root);
        self.repo = Repo::discover(&root);
        self.git = RepoStatus::default();
        window.set_window_title(&format!("{} — Tusk", self.name));
        let r = root.clone();
        cx.spawn(async move |this, cx| {
            let files = cx.background_executor().spawn(async move { list_files(&r, 200_000) }).await;
            let _ = this.update(cx, |w, cx| {
                w.files = Arc::new(files);
                cx.notify();
            });
        })
        .detach();
        if self.php.is_none() {
            cx.spawn(async move |this, cx| {
                let v = cx.background_executor().spawn(async move { php_version() }).await;
                let _ = this.update(cx, |w, cx| {
                    w.php = v;
                    cx.notify();
                });
            })
            .detach();
        }
        self.start_indexing(cx);
        self.refresh_git(cx);
        let reopen: Vec<PathBuf> = cx.global::<AppState>().open_files.get(&root).cloned().unwrap_or_default();
        for p in reopen.iter().filter(|p| p.is_file()).take(12) {
            self.open_file(p.clone(), false, window, cx);
        }
        if let Some(i) = self.tabs.len().checked_sub(1) {
            self.activate(i, window, cx);
        } else {
            window.focus(&self.focus, cx);
        }
        cx.notify();
    }

    fn remember_open_files(&mut self, root: &Path, cx: &mut App) {
        let mut paths: Vec<PathBuf> = self.all_tabs().map(|t| t.path.clone()).collect();
        paths.dedup();
        if let Some(a) = self.active.and_then(|i| self.tabs.get(i)) {
            paths.retain(|p| p != &a.path);
            paths.push(a.path.clone());
        }
        update_state(cx, |s| {
            s.open_files.insert(root.to_path_buf(), paths);
        });
    }

    pub fn save_session(&mut self, cx: &mut App) {
        if let Some(r) = self.root.clone() {
            self.remember_open_files(&r, cx);
        }
    }

    pub fn close_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.save_session(cx);
        self.watcher = None;
        self.watch_task = None;
        self.root = None;
        self.tree = None;
        self.tabs.clear();
        self.other = None;
        self.focus_left = true;
        self.terminals.clear();
        self.active_term = 0;
        self.active = None;
        self.tool = None;
        self.routes_view = None;
        self.artisan_view = None;
        self.laravel = false;
        self.has_tests = false;
        self.tasks_view = None;
        self.right_open = false;
        self.has_quality = false;
        self.analysis_view = None;
        self.external.clear();
        self.models_view = None;
        self.tinker_view = None;
        self.env_view = None;
        self.db_view = None;
        self.debug = None;
        self.breakpoints.clear();
        self.tests_view = None;
        self.repo = None;
        self.git = RepoStatus::default();
        self.index = Arc::new(RwLock::new(Index::new()));
        self.indexing = None;
        self.index_task = None;
        self.index_summary = None;
        window.set_window_title("Tusk");
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn start_indexing(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.root.clone() else { return };
        let done = Arc::new(AtomicUsize::new(0));
        let total = Arc::new(AtomicUsize::new(0));
        self.indexing = Some(Indexing { done: done.clone(), total: total.clone(), started: Instant::now() });
        self.index_summary = None;
        let index = Arc::new(RwLock::new(Index::new()));
        self.index = index.clone();
        for t in self.all_tabs() {
            let idx = index.clone();
            t.editor.update(cx, |e, _| e.index = Some(idx));
        }
        let (d2, t2) = (done.clone(), total.clone());
        let work = cx.background_executor().spawn(async move {
            let cache = tusk_php::cache::location(&root);
            let res = tusk_php::index::scan_cached(&root, cache.as_deref(), |n, tot| {
                d2.store(n, Ordering::Relaxed);
                t2.store(tot, Ordering::Relaxed);
            });
            let mut idx = Index::new();
            let reused = res.reused;
            for (p, syms) in res.files {
                idx.update_file(p, syms);
            }
            (idx, reused)
        });
        self.index_task = Some(cx.spawn(async move |this, cx| {
            let ticker = {
                let this = this.clone();
                let mut cx2 = cx.clone();
                async move {
                    loop {
                        cx2.background_executor().timer(Duration::from_millis(150)).await;
                        if this.update(&mut cx2, |_, cx| cx.notify()).is_err() {
                            break;
                        }
                    }
                }
            };
            let tick = cx.foreground_executor().spawn(ticker);
            let (built, reused) = work.await;
            drop(tick);
            let _ = this.update(cx, |w, cx| {
                let files = built.file_count();
                let syms = built.symbol_count();
                if let Ok(mut g) = index.write() {
                    *g = built;
                }
                for t in w.all_tabs() {
                    if let Some(s) = t.editor.read(cx).extract_symbols()
                        && let Ok(mut g) = index.write() {
                            g.update_file(t.path.clone(), s);
                        }
                }
                let ms = w.indexing.as_ref().map(|i| i.started.elapsed().as_millis()).unwrap_or(0);
                w.indexing = None;
                let cached = if reused > 0 { format!(" · {} from cache", fmt_n(reused)) } else { String::new() };
                w.index_summary = Some(format!("{} files · {} symbols · {:.1}s{cached}", fmt_n(files), fmt_n(syms), ms as f64 / 1000.));
                cx.notify();
            });
        }));
    }

    pub fn index_progress(&self) -> Option<(usize, usize)> {
        self.indexing.as_ref().map(|i| (i.done.load(Ordering::Relaxed), i.total.load(Ordering::Relaxed)))
    }

    pub fn refresh_git(&mut self, cx: &mut Context<Self>) {
        let Some(repo) = self.repo.clone() else { return };
        let paths: Vec<(PathBuf, Option<String>)> = self.all_tabs().map(|t| (t.path.clone(), self.git_rel(&t.path))).collect();
        cx.spawn(async move |this, cx| {
            let (status, branches, log, bases) = cx
                .background_executor()
                .spawn(async move {
                    let status = repo.status().unwrap_or_default();
                    let branches = repo.branches().unwrap_or_default();
                    let log = repo.log(120).unwrap_or_default();
                    let bases: Vec<(PathBuf, Option<String>)> = paths
                        .into_iter()
                        .map(|(p, rel)| {
                            let base = rel.and_then(|r| {
                                if status.entries.iter().any(|e| e.path == r && e.unstaged == Some(tusk_git::FileStatus::Untracked)) {
                                    Some(String::new())
                                } else {
                                    repo.index_content(&r).or_else(|| repo.head_content(&r))
                                }
                            });
                            (p, base)
                        })
                        .collect();
                    (status, branches, log, bases)
                })
                .await;
            let _ = this.update(cx, |w, cx| {
                w.git = status;
                w.branches = branches;
                w.log = log;
                for (p, base) in bases {
                    for t in w.all_tabs().filter(|t| t.path == p) {
                        t.editor.update(cx, |e, cx| {
                            e.set_base_text(base.clone());
                            cx.notify();
                        });
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn reload_changed_files(&mut self, cx: &mut Context<Self>) {
        for t in self.all_tabs() {
            let dirty = t.editor.read(cx).is_dirty();
            if dirty {
                continue;
            }
            if let Ok(disk) = std::fs::read_to_string(&t.path) {
                let same = t.editor.read(cx).text().as_str() == disk.replace("\r\n", "\n").as_str() || *t.editor.read(cx).text() == disk;
                if !same {
                    t.editor.update(cx, |e, cx| e.reload_from_disk(&disk, cx));
                }
            }
        }
        if let Some(tree) = self.tree.as_mut() {
            tree.invalidate();
        }
    }

    pub fn open_file(&mut self, path: PathBuf, activate: bool, window: &mut Window, cx: &mut Context<Self>) -> Option<usize> {
        if let Some(i) = self.tabs.iter().position(|t| t.path == path) {
            if activate {
                self.activate(i, window, cx);
            }
            return Some(i);
        }
        let meta = std::fs::metadata(&path).ok();
        if meta.as_ref().map(|m| m.len() > 30_000_000).unwrap_or(false) {
            self.flash("File is too large to open", Tone::Warn, cx);
            return None;
        }
        let bytes = match std::fs::read(&path) {
            Ok(b) => b,
            Err(e) => {
                self.flash(format!("Could not open {}: {e}", path.display()), Tone::Err, cx);
                return None;
            }
        };
        let content = match String::from_utf8(bytes) {
            Ok(s) => s,
            Err(_) => {
                self.flash("Binary file, not opened", Tone::Warn, cx);
                return None;
            }
        };
        let index = self.index.clone();
        let p = path.clone();
        let ext = self.external.get(&p).cloned();
        let bps = self.breakpoints.get(&path).cloned().unwrap_or_default();
        let editor = cx.new(|cx| {
            let mut e = Editor::open_file(p, &content, index, cx);
            if let Some(d) = ext {
                e.set_external(d, cx);
            }
            e.breakpoints = bps;
            e
        });
        let sub = cx.subscribe_in(&editor, window, |this, ed, ev: &EditorEvent, window, cx| this.on_editor_event(ed.clone(), ev, window, cx));
        let at = self.active.map(|a| a + 1).unwrap_or(self.tabs.len()).min(self.tabs.len());
        self.tabs.insert(at, Tab { editor, path: path.clone(), _sub: sub });
        if let Some(a) = self.active
            && a >= at {
                self.active = Some(a + 1);
            }
        self.refresh_git(cx);
        if activate {
            self.activate(at, window, cx);
        }
        Some(at)
    }

    pub fn activate(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        if i >= self.tabs.len() {
            return;
        }
        self.active = Some(i);
        self.tool = None;
        let path = self.tabs[i].path.clone();
        if let Some(row) = self.tree.as_mut().and_then(|t| t.reveal(&path)) {
            self.tree_scroll.scroll_to_item(row, gpui::ScrollStrategy::Nearest);
        }
        let ed = self.tabs[i].editor.clone();
        window.focus(&ed.read(cx).focus.clone(), cx);
        cx.notify();
    }

    pub fn close_tab(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        if i >= self.tabs.len() {
            return;
        }
        if self.tabs[i].editor.read(cx).is_dirty() {
            let ed = self.tabs[i].editor.clone();
            let saved = ed.update(cx, |e, cx| e.save(cx));
            if let Err(e) = saved {
                self.flash(format!("Could not save before closing: {e}"), Tone::Err, cx);
                return;
            }
        }
        self.tabs.remove(i);
        self.active = match self.active {
            _ if self.tabs.is_empty() => None,
            Some(a) if a > i => Some(a - 1),
            Some(a) if a == i => Some(i.min(self.tabs.len() - 1)),
            other => other,
        };
        match self.active {
            Some(a) => self.activate(a, window, cx),
            None => window.focus(&self.focus, cx),
        }
        self.collapse_empty_pane(window, cx);
        cx.notify();
    }

    fn on_editor_event(&mut self, ed: Entity<Editor>, ev: &EditorEvent, window: &mut Window, cx: &mut Context<Self>) {
        match ev {
            EditorEvent::OpenLocation(loc) => {
                self.push_history(cx);
                self.open_location(loc.clone(), window, cx);
            }
            EditorEvent::Status(s) => self.flash(s.clone(), Tone::Neutral, cx),
            EditorEvent::LaravelGoto(k, v) => self.laravel_goto(k, v, window, cx),
            EditorEvent::AddMethod(stub) => {
                self.push_history(cx);
                if let Some(i) = self.open_file(stub.path.clone(), true, window, cx) {
                    let stub = stub.clone();
                    self.tabs[i].editor.update(cx, |e, cx| e.add_method(&stub, cx));
                }
            }
            EditorEvent::ToggleBreakpoint(row) => {
                if let Some(p) = ed.read(cx).path.clone() {
                    self.toggle_breakpoint_at(p, *row, cx);
                }
            }
            EditorEvent::Saved => {
                self.sync_twins(&ed, true, cx);
                self.update_index_for(&ed, cx);
                self.refresh_git(cx);
                if let (Some(tv), Some(p)) = (self.tests_view.as_ref().map(|v| v.0.clone()), ed.read(cx).path.clone()) {
                    tv.update(cx, |v, cx| v.on_saved(&p, cx));
                }
                if let (Some(tv), Some(p)) = (self.tasks_view.as_ref().map(|v| v.0.clone()), ed.read(cx).path.clone())
                    && TasksView::is_task_file(&p)
                {
                    tv.update(cx, |v, cx| v.reload(cx));
                }
                if self.analysis_view.is_none()
                    && cx.global::<Settings>().format_on_save
                    && let Some(root) = self.root.clone()
                    && root.join("vendor/bin/pint").exists()
                {
                    let v = cx.new(|cx| AnalysisView::new(root, window, cx));
                    let sub = cx.subscribe_in(&v, window, |w, _, ev: &ToolEvent, window, cx| w.on_tool_event(ev, window, cx));
                    self.analysis_view = Some((v, sub));
                }
                if let (Some(av), Some(p)) = (self.analysis_view.as_ref().map(|v| v.0.clone()), ed.read(cx).path.clone()) {
                    av.update(cx, |v, cx| v.on_saved(&p, cx));
                }
                let name = ed.read(cx).path.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                self.flash(format!("Saved {name}"), Tone::Ok, cx);
            }
            EditorEvent::Edited => {
                self.sync_twins(&ed, false, cx);
                let ed2 = ed.clone();
                self.reindex_task = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(Duration::from_millis(700)).await;
                    let _ = this.update(cx, |w, cx| w.update_index_for(&ed2, cx));
                }));
                cx.notify();
            }
            EditorEvent::CursorMoved => cx.notify(),
            _ => {}
        }
    }

    fn update_index_for(&mut self, ed: &Entity<Editor>, cx: &mut Context<Self>) {
        let e = ed.read(cx);
        let (Some(path), Some(syms)) = (e.path.clone(), e.extract_symbols()) else { return };
        if let Ok(mut g) = self.index.write() {
            g.update_file(path, syms);
        }
    }

    pub fn open_location(&mut self, loc: Location, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(i) = self.open_file(loc.path.clone(), true, window, cx) {
            let ed = self.tabs[i].editor.clone();
            ed.update(cx, |e, cx| e.select_range(loc.range.start..loc.range.start, cx));
        }
    }

    fn current_pos(&self, cx: &App) -> Option<(PathBuf, usize)> {
        let t = self.active.and_then(|i| self.tabs.get(i))?;
        Some((t.path.clone(), t.editor.read(cx).selection().head))
    }

    pub(super) fn push_history(&mut self, cx: &mut Context<Self>) {
        if let Some(pos) = self.current_pos(cx) {
            self.history.truncate(self.hist_pos);
            if self.history.last() != Some(&pos) {
                self.history.push(pos);
            }
            self.hist_pos = self.history.len();
        }
    }

    fn go_history(&mut self, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        if back {
            if self.hist_pos == 0 {
                return;
            }
            if self.hist_pos == self.history.len()
                && let Some(pos) = self.current_pos(cx) {
                    self.history.push(pos);
                }
            self.hist_pos -= 1;
        } else {
            if self.hist_pos + 1 >= self.history.len() {
                return;
            }
            self.hist_pos += 1;
        }
        let (path, off) = self.history[self.hist_pos].clone();
        if let Some(i) = self.open_file(path, true, window, cx) {
            let ed = self.tabs[i].editor.clone();
            ed.update(cx, |e, cx| e.select_range(off..off, cx));
        }
    }

    pub fn open_palette(&mut self, mode: PaletteMode, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.root.clone() else {
            if mode == PaletteMode::Actions {
                self.open_palette_inner(mode, PathBuf::new(), window, cx);
            }
            return;
        };
        if let Some((p, _)) = &self.palette
            && p.read(cx).mode == mode {
                self.close_palette(window, cx);
                return;
            }
        self.open_palette_inner(mode, root, window, cx);
    }

    fn open_palette_inner(&mut self, mode: PaletteMode, root: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let line_count = self.active_editor().map(|e| e.read(cx).buffer.line_count()).unwrap_or(1);
        let initial = match mode {
            PaletteMode::Symbols | PaletteMode::Everywhere => self.selected_word(cx).unwrap_or_default(),
            _ => String::new(),
        };
        let init = PaletteInit {
            mode,
            root,
            files: self.files.clone(),
            recent: self.recent_files(),
            actions: self.actions.clone(),
            index: self.index.clone(),
            branches: self.branches.clone(),
            current_branch: self.git.branch.clone(),
            line_count,
            initial,
        };
        let palette = cx.new(|cx| Palette::new(init, window, cx));
        let sub = cx.subscribe_in(&palette, window, |this, _, ev: &PaletteEvent, window, cx| match ev {
            PaletteEvent::Dismiss => this.close_palette(window, cx),
            PaletteEvent::Confirm(c) => {
                let c = c.clone();
                this.close_palette(window, cx);
                this.apply_choice(c, window, cx);
            }
        });
        let fh = palette.read(cx).focus_handle(cx);
        window.focus(&fh, cx);
        self.palette = Some((palette, sub));
        cx.notify();
    }

    pub fn palette(&self) -> Option<&Entity<Palette>> {
        self.palette.as_ref().map(|(p, _)| p)
    }

    pub fn close_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.palette = None;
        match self.active_editor() {
            Some(e) => window.focus(&e.read(cx).focus.clone(), cx),
            None => window.focus(&self.focus, cx),
        }
        cx.notify();
    }

    fn selected_word(&self, cx: &App) -> Option<String> {
        let e = self.active_editor()?.read(cx);
        let sel = e.selection();
        if sel.is_empty() || sel.end() - sel.start() > 80 {
            return None;
        }
        let s = e.buffer.slice(sel.range());
        (!s.contains('\n')).then_some(s)
    }

    fn apply_choice(&mut self, c: Choice, window: &mut Window, cx: &mut Context<Self>) {
        match c {
            Choice::File(p) => {
                self.push_history(cx);
                self.open_file(p, true, window, cx);
            }
            Choice::Action(i) => {
                if let Some(a) = self.actions.get(i) {
                    let action = a.action.boxed_clone();
                    window.focus(&self.focus, cx);
                    window.dispatch_action(action, cx);
                }
            }
            Choice::Symbol { path, range } => {
                self.push_history(cx);
                if let Some(i) = self.open_file(path, true, window, cx) {
                    let ed = self.tabs[i].editor.clone();
                    ed.update(cx, |e, cx| e.select_range(range.start..range.end, cx));
                }
            }
            Choice::Line(row, col) => {
                if let Some(e) = self.active_editor().cloned() {
                    self.push_history(cx);
                    e.update(cx, |e, cx| e.go_to_line(row, col, cx));
                }
            }
            Choice::Branch(b) => self.checkout(b, cx),
        }
    }

    fn checkout(&mut self, branch: String, cx: &mut Context<Self>) {
        let Some(repo) = self.repo.clone() else { return };
        let dirty = self.all_tabs().any(|t| t.editor.read(cx).is_dirty());
        if dirty {
            self.flash("Save open files before switching branches", Tone::Warn, cx);
            return;
        }
        self.git_busy = Some("Switching branch");
        cx.notify();
        cx.spawn(async move |this, cx| {
            let (label, res) = cx
                .background_executor()
                .spawn(async move {
                    match branch.strip_prefix('+') {
                        Some(n) => (n.to_string(), repo.create_branch(n)),
                        None => (branch.clone(), repo.checkout(&branch)),
                    }
                })
                .await;
            let _ = this.update(cx, |w, cx| {
                w.git_busy = None;
                match res {
                    Ok(()) => w.flash(format!("Switched to {label}"), Tone::Ok, cx),
                    Err(e) => w.flash(format!("Checkout failed: {e}"), Tone::Err, cx),
                }
                w.reload_changed_files(cx);
                w.refresh_git(cx);
            });
        })
        .detach();
    }

    pub fn git_op(&mut self, label: &'static str, cx: &mut Context<Self>, f: impl FnOnce(&Repo) -> anyhow::Result<String> + Send + 'static) {
        let Some(repo) = self.repo.clone() else { return };
        self.git_busy = Some(label);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let res = cx.background_executor().spawn(async move { f(&repo) }).await;
            let _ = this.update(cx, |w, cx| {
                w.git_busy = None;
                match res {
                    Ok(msg) if !msg.trim().is_empty() => w.flash(msg.lines().last().unwrap_or("").to_string(), Tone::Ok, cx),
                    Ok(_) => {}
                    Err(e) => w.flash(format!("{label} failed: {}", e.to_string().lines().last().unwrap_or("")), Tone::Err, cx),
                }
                w.reload_changed_files(cx);
                w.refresh_git(cx);
            });
        })
        .detach();
    }

    pub fn stage(&mut self, paths: Vec<String>, stage: bool, cx: &mut Context<Self>) {
        self.git_op(if stage { "Stage" } else { "Unstage" }, cx, move |r| {
            let refs: Vec<&str> = paths.iter().map(|s| s.as_str()).collect();
            if stage { r.stage(&refs) } else { r.unstage(&refs) }.map(|_| String::new())
        });
    }

    pub fn discard(&mut self, path: String, cx: &mut Context<Self>) {
        self.git_op("Discard", cx, move |r| r.discard(&[path.as_str()]).map(|_| String::new()));
    }

    pub fn do_commit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let msg = self.commit_input.read(cx).text().trim().to_string();
        if msg.is_empty() {
            self.flash("Write a commit message first", Tone::Warn, cx);
            let f = self.commit_input.read(cx).focus.clone();
            window.focus(&f, cx);
            return;
        }
        for t in self.all_tabs() {
            if t.editor.read(cx).is_dirty() {
                let _ = t.editor.update(cx, |e, cx| e.save(cx));
            }
        }
        let staged = self.git.staged().count();
        let all: Vec<String> = if staged == 0 { self.git.entries.iter().map(|e| e.path.clone()).collect() } else { Vec::new() };
        if staged == 0 && all.is_empty() && !self.amend {
            self.flash("Nothing to commit", Tone::Neutral, cx);
            return;
        }
        let amend = self.amend;
        let input = self.commit_input.clone();
        let Some(repo) = self.repo.clone() else { return };
        self.git_busy = Some("Committing");
        cx.notify();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    if !all.is_empty() {
                        let refs: Vec<&str> = all.iter().map(|s| s.as_str()).collect();
                        repo.stage(&refs)?;
                    }
                    repo.commit(&msg, amend)
                })
                .await;
            let _ = this.update(cx, |w, cx| {
                w.git_busy = None;
                match res {
                    Ok(hash) => {
                        input.update(cx, |e, cx| e.set_text("", cx));
                        w.amend = false;
                        w.flash(format!("Committed {}", hash.trim().chars().take(8).collect::<String>()), Tone::Ok, cx);
                    }
                    Err(e) => w.flash(format!("Commit failed: {}", e.to_string().lines().next().unwrap_or("")), Tone::Err, cx),
                }
                w.refresh_git(cx);
            });
        })
        .detach();
    }

    fn schedule_search(&mut self, cx: &mut Context<Self>) {
        self.search_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(250)).await;
            let _ = this.update(cx, |w, cx| w.run_search(cx));
        }));
    }

    pub fn run_search(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.root.clone() else { return };
        let q = self.search_input.read(cx).text().to_string();
        if q.trim().len() < 2 {
            self.search_hits.clear();
            self.search_rows.clear();
            self.search_running = false;
            cx.notify();
            return;
        }
        self.search_running = true;
        cx.notify();
        self.search_task = Some(cx.spawn(async move |this, cx| {
            let (hits, truncated) = cx.background_executor().spawn(async move { search(&root, &q, 3000) }).await;
            let _ = this.update(cx, |w, cx| {
                let mut rows = Vec::new();
                let mut i = 0;
                while i < hits.len() {
                    let rel = hits[i].rel.clone();
                    let start = i;
                    while i < hits.len() && hits[i].rel == rel {
                        i += 1;
                    }
                    rows.push(SearchRow::File { rel, count: i - start });
                    rows.extend((start..i).map(SearchRow::Hit));
                }
                w.search_hits = hits;
                w.search_rows = rows;
                w.search_truncated = truncated;
                w.search_running = false;
                cx.notify();
            });
        }));
    }

    pub fn open_search_hit(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(h) = self.search_hits.get(i).cloned() else { return };
        self.push_history(cx);
        if let Some(t) = self.open_file(h.path.clone(), true, window, cx) {
            let ed = self.tabs[t].editor.clone();
            ed.update(cx, |e, cx| e.select_range(h.range.clone(), cx));
        }
    }

    pub fn tree_click(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = self.tree.as_ref().and_then(|t| t.rows.get(i)).cloned() else { return };
        if row.is_dir {
            if let Some(t) = self.tree.as_mut() {
                t.toggle(&row.path);
            }
            cx.notify();
        } else {
            self.push_history(cx);
            self.open_file(row.path, true, window, cx);
        }
    }

    fn recent_files(&self) -> Vec<String> {
        let active = self.active.and_then(|i| self.tabs.get(i)).map(|t| t.path.clone());
        let mut out: Vec<String> = Vec::new();
        for p in self.history.iter().rev().map(|(p, _)| p.clone()).chain(self.tabs.iter().rev().map(|t| t.path.clone())) {
            if Some(&p) == active.as_ref() {
                continue;
            }
            let rel = self.rel(&p);
            if !out.contains(&rel) {
                out.push(rel);
            }
        }
        out.truncate(12);
        out
    }

        pub fn reveal_active(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.active.and_then(|i| self.tabs.get(i)).map(|t| t.path.clone()) else { return };
        if let Some(i) = self.tree.as_mut().and_then(|t| t.reveal(&path)) {
            self.side = Side::Explorer;
            self.side_open = true;
            self.tree_scroll.scroll_to_item(i, gpui::ScrollStrategy::Center);
        }
        cx.notify();
    }

    pub fn copy_path(&mut self, cx: &mut Context<Self>) {
        if let Some(p) = self.active.and_then(|i| self.tabs.get(i)).map(|t| self.rel(&t.path)) {
            cx.write_to_clipboard(ClipboardItem::new_string(p.clone()));
            self.flash(format!("Copied {p}"), Tone::Neutral, cx);
        }
    }

    pub fn new_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.root.clone() else { return };
        let dir = self
            .active
            .and_then(|i| self.tabs.get(i))
            .and_then(|t| t.path.parent().map(Path::to_path_buf))
            .unwrap_or_else(|| root.clone());
        let rx = cx.prompt_for_new_path(&dir, Some("NewClass.php"));
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(path))) = rx.await else { return };
            let _ = this.update_in(cx, |w, window, cx| {
                if !path.exists() {
                    let content = if path.extension().is_some_and(|e| e == "php") { php_stub(&root, &path) } else { String::new() };
                    if let Some(parent) = path.parent() {
                        let _ = std::fs::create_dir_all(parent);
                    }
                    if let Err(e) = std::fs::write(&path, content) {
                        w.flash(format!("Could not create file: {e}"), Tone::Err, cx);
                        return;
                    }
                    if let Some(t) = w.tree.as_mut() {
                        t.invalidate();
                    }
                    let rel = w.rel(&path);
                    let mut files = (*w.files).clone();
                    files.push(rel);
                    w.files = Arc::new(files);
                    w.refresh_git(cx);
                }
                w.open_file(path, true, window, cx);
            });
        })
        .detach();
    }

    pub fn open_project_in(&mut self, p: PathBuf, new_window: bool, window: &mut Window, cx: &mut Context<Self>) {
        let p = p.canonicalize().unwrap_or(p);
        let elsewhere = cx.windows().into_iter().filter_map(|h| h.downcast::<Workspace>()).any(|h| {
            h.window_id() != window.window_handle().window_id() && h.read(cx).ok().and_then(|w| w.root.clone()).as_ref() == Some(&p)
        });
        if new_window && self.root.is_some() || elsewhere {
            crate::open_window(Some(p), cx);
        } else {
            self.open_project(p, window, cx);
        }
    }

    pub fn prompt_open_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.prompt_open_folder_in(false, window, cx);
    }

    pub fn prompt_open_folder_in(&mut self, new_window: bool, window: &mut Window, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions { files: false, directories: true, multiple: false, prompt: Some("Open".into()) });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await
                && let Some(p) = paths.into_iter().next() {
                    let _ = this.update_in(cx, |w, window, cx| w.open_project_in(p, new_window, window, cx));
                }
        })
        .detach();
    }

    pub fn toggle_theme(&mut self, cx: &mut Context<Self>) {
        let light = cx.global::<Theme>().dark;
        cx.set_global(if light { Theme::light() } else { Theme::dark() });
        update_state(cx, |s| s.light = light);
        cx.refresh_windows();
    }

    pub fn problem_count(&self, cx: &App) -> (usize, usize) {
        let mut e = 0;
        let mut w = 0;
        for t in &self.tabs {
            for d in &t.editor.read(cx).diagnostics {
                match d.severity {
                    tusk_php::Severity::Error => e += 1,
                    _ => w += 1,
                }
            }
        }
        (e, w)
    }

    pub fn on_shift(&mut self, shift: bool, others: bool, window: &mut Window, cx: &mut Context<Self>) {
        if others {
            self.last_shift = None;
            self.shift_clean = false;
            return;
        }
        if shift {
            self.shift_clean = true;
            return;
        }
        if !self.shift_clean {
            return;
        }
        self.shift_clean = false;
        let now = Instant::now();
        match self.last_shift {
            Some(t) if now.duration_since(t) < Duration::from_millis(350) => {
                self.last_shift = None;
                if self.palette.is_none() {
                    self.open_palette(PaletteMode::Everywhere, window, cx);
                }
            }
            _ => self.last_shift = Some(now),
        }
    }

    pub fn dirty_paths(&self, cx: &App) -> HashSet<PathBuf> {
        self.all_tabs().filter(|t| t.editor.read(cx).is_dirty()).map(|t| t.path.clone()).collect()
    }

    pub fn register_actions(&self, d: gpui::Stateful<gpui::Div>, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        use gpui::InteractiveElement;
        d.on_action(cx.listener(|w, _: &ShowRoutes, window, cx| w.show_tool(Tool::Routes, window, cx)))
            .on_action(cx.listener(|w, _: &ShowArtisan, window, cx| w.show_tool(Tool::Artisan, window, cx)))
            .on_action(cx.listener(|w, _: &ShowTests, window, cx| w.show_tool(Tool::Tests, window, cx)))
            .on_action(cx.listener(|w, _: &ShowModels, window, cx| w.show_tool(Tool::Models, window, cx)))
            .on_action(cx.listener(|w, _: &ShowTinker, window, cx| w.show_tool(Tool::Tinker, window, cx)))
            .on_action(cx.listener(|w, _: &ShowEnv, window, cx| w.show_tool(Tool::Env, window, cx)))
            .on_action(cx.listener(|w, _: &ShowDatabase, window, cx| w.show_tool(Tool::Db, window, cx)))
            .on_action(cx.listener(|w, _: &ToggleBreakpoint, _, cx| w.toggle_breakpoint_here(cx)))
            .on_action(cx.listener(|w, _: &ToggleDebugListen, window, cx| w.toggle_listening(window, cx)))
            .on_action(cx.listener(|w, _: &ShowDebugger, _, cx| {
                w.set_bottom(Some(Bottom::Debug));
                cx.notify();
            }))
            .on_action(cx.listener(|w, _: &DebugResume, _, cx| w.debug_cmd(crate::debugger::Cmd::Run, cx)))
            .on_action(cx.listener(|w, _: &DebugStepOver, _, cx| w.debug_cmd(crate::debugger::Cmd::StepOver, cx)))
            .on_action(cx.listener(|w, _: &DebugStepInto, _, cx| w.debug_cmd(crate::debugger::Cmd::StepInto, cx)))
            .on_action(cx.listener(|w, _: &DebugStepOut, _, cx| w.debug_cmd(crate::debugger::Cmd::StepOut, cx)))
            .on_action(cx.listener(|w, _: &DebugStop, _, cx| w.debug_cmd(crate::debugger::Cmd::Stop, cx)))
            .on_action(cx.listener(|w, _: &ShowQuality, window, cx| w.show_tool(Tool::Quality, window, cx)))
            .on_action(cx.listener(|w, _: &ToggleTasks, window, cx| w.toggle_tasks(window, cx)))
            .on_action(cx.listener(|w, _: &OpenFolder, window, cx| w.prompt_open_folder(window, cx)))
            .on_action(cx.listener(|w, _: &OpenFolderNewWindow, window, cx| w.prompt_open_folder_in(true, window, cx)))
            .on_action(cx.listener(|w, _: &SearchEverywhere, window, cx| w.open_palette(PaletteMode::Everywhere, window, cx)))
            .on_action(cx.listener(|w, _: &FindFile, window, cx| w.open_palette(PaletteMode::Files, window, cx)))
            .on_action(cx.listener(|w, _: &FindAction, window, cx| w.open_palette(PaletteMode::Actions, window, cx)))
            .on_action(cx.listener(|w, _: &FindSymbol, window, cx| w.open_palette(PaletteMode::Symbols, window, cx)))
            .on_action(cx.listener(|w, _: &GoToLine, window, cx| {
                if w.active.is_some() {
                    w.open_palette(PaletteMode::Line, window, cx)
                }
            }))
            .on_action(cx.listener(|w, _: &FindInFiles, window, cx| {
                if w.root.is_none() {
                    return;
                }
                w.side = Side::Search;
                w.side_open = true;
                if let Some(s) = w.selected_word(cx) {
                    w.search_input.update(cx, |e, cx| e.set_text(&s, cx));
                    w.run_search(cx);
                }
                let f = w.search_input.read(cx).focus.clone();
                window.focus(&f, cx);
                cx.notify();
            }))
            .on_action(cx.listener(|w, _: &ToggleBottomPanel, window, cx| w.toggle_bottom(window, cx)))
            .on_action(cx.listener(|w, _: &ToggleTerminal, window, cx| w.toggle_terminal(window, cx)))
            .on_action(cx.listener(|w, _: &NewTerminal, window, cx| w.new_terminal(None, window, cx)))
            .on_action(cx.listener(|w, _: &RunTests, window, cx| w.run_tests(window, cx)))
            .on_action(cx.listener(|w, _: &ShowExplorer, _, cx| {
                w.side_open = !(w.side_open && w.side == Side::Explorer);
                w.side = Side::Explorer;
                cx.notify();
            }))
            .on_action(cx.listener(|w, _: &ShowSearch, window, cx| {
                w.side = Side::Search;
                w.side_open = true;
                let f = w.search_input.read(cx).focus.clone();
                window.focus(&f, cx);
                cx.notify();
            }))
            .on_action(cx.listener(|w, _: &ShowGit, _, cx| {
                w.side_open = !(w.side_open && w.side == Side::Git);
                w.side = Side::Git;
                w.refresh_git(cx);
                cx.notify();
            }))
            .on_action(cx.listener(|w, _: &ShowProblems, _, cx| {
                let next = if w.bottom == Some(Bottom::Problems) { None } else { Some(Bottom::Problems) };
                w.set_bottom(next);
                cx.notify();
            }))
            .on_action(cx.listener(|w, _: &ShowLog, _, cx| {
                w.set_bottom(Some(Bottom::History));
                w.refresh_git(cx);
                cx.notify();
            }))
            .on_action(cx.listener(|w, _: &Commit, window, cx| {
                if w.repo.is_none() {
                    return;
                }
                w.side = Side::Git;
                w.side_open = true;
                let f = w.commit_input.read(cx).focus.clone();
                window.focus(&f, cx);
                w.refresh_git(cx);
                cx.notify();
            }))
            .on_action(cx.listener(|w, _: &RefreshGit, _, cx| w.refresh_git(cx)))
            .on_action(cx.listener(|w, _: &CloseTab, window, cx| {
                if w.palette.is_some() {
                    w.close_palette(window, cx);
                } else if let Some(i) = w.active {
                    w.close_tab(i, window, cx);
                }
            }))
            .on_action(cx.listener(|w, _: &NextTab, window, cx| {
                if let Some(a) = w.active {
                    let n = w.tabs.len();
                    w.activate((a + 1) % n, window, cx);
                }
            }))
            .on_action(cx.listener(|w, _: &PrevTab, window, cx| {
                if let Some(a) = w.active {
                    let n = w.tabs.len();
                    w.activate((a + n - 1) % n, window, cx);
                }
            }))
            .on_action(cx.listener(|w, _: &ToggleTheme, _, cx| w.toggle_theme(cx)))
            .on_action(cx.listener(|w, _: &NavigateBack, window, cx| w.go_history(true, window, cx)))
            .on_action(cx.listener(|w, _: &NavigateForward, window, cx| w.go_history(false, window, cx)))
            .on_action(cx.listener(|w, _: &CopyPath, _, cx| w.copy_path(cx)))
            .on_action(cx.listener(|w, _: &NewFile, window, cx| w.new_file(window, cx)))
            .on_action(cx.listener(|w, _: &OpenSettings, window, cx| w.open_settings(window, cx)))
            .on_action(cx.listener(|w, _: &FindUsages, window, cx| w.find_usages(window, cx)))
            .on_action(cx.listener(|w, _: &RenameSymbol, window, cx| w.start_rename_symbol(window, cx)))
            .on_action(cx.listener(|w, _: &SplitRight, window, cx| w.split_right(window, cx)))
            .on_action(cx.listener(|w, _: &FocusOtherPane, window, cx| w.focus_other_pane(window, cx)))
            .on_action(cx.listener(|w, _: &CloseSplit, window, cx| w.close_split(window, cx)))
            .on_action(cx.listener(|w, _: &IncreaseFontSize, _, cx| w.bump_font(1., cx)))
            .on_action(cx.listener(|w, _: &DecreaseFontSize, _, cx| w.bump_font(-1., cx)))
            .on_action(cx.listener(|w, _: &ResetFontSize, _, cx| w.bump_font(0., cx)))
            .on_action(cx.listener(|w, _: &RenameFile, window, cx| {
                if let Some(p) = w.active.and_then(|i| w.tabs.get(i)).map(|t| t.path.clone()) {
                    w.start_name_prompt(fileops::NameKind::Rename(p), window, cx);
                }
            }))
            .on_action(cx.listener(|w, _: &Quit, _, cx| {
                w.save_session(cx);
                cx.quit();
            }))
            .on_action(cx.listener(|w, _: &CloseProject, window, cx| w.close_project(window, cx)))
            .on_action(cx.listener(|w, _: &ReindexProject, _, cx| {
                w.start_indexing(cx);
                cx.notify();
            }))
            .on_action(cx.listener(|w, _: &ToggleSidebar, _, cx| {
                w.side_open = !w.side_open;
                cx.notify();
            }))
    }
}

fn fmt_n(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(' ');
        }
        out.push(c);
    }
    out
}

fn search(root: &Path, q: &str, limit: usize) -> (Vec<SearchHit>, bool) {
    let smart_case = q.chars().any(|c| c.is_uppercase());
    let pat = format!("{}{}", if smart_case { "" } else { "(?i)" }, regex::escape(q));
    let Ok(re) = regex::Regex::new(&pat) else { return (Vec::new(), false) };
    let mut out = Vec::new();
    let walker = ignore::WalkBuilder::new(root).hidden(false).git_ignore(true).filter_entry(|e| e.file_name() != ".git").build();
    let mut paths: Vec<PathBuf> = walker.flatten().filter(|e| e.file_type().map(|t| t.is_file()).unwrap_or(false)).map(|e| e.into_path()).collect();
    paths.sort();
    for p in paths {
        if std::fs::metadata(&p).map(|m| m.len() > 4_000_000).unwrap_or(true) {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&p) else { continue };
        let rel = p.strip_prefix(root).map(|r| r.to_string_lossy().to_string()).unwrap_or_default();
        let mut line_start = 0;
        for (ln, line) in text.split('\n').enumerate() {
            for m in re.find_iter(line) {
                let lead = line.len() - line.trim_start().len();
                let shown_start = lead.min(m.start());
                let shown: String = line[shown_start..].chars().take(220).collect();
                let hs = m.start() - shown_start;
                let he = (m.end() - shown_start).min(shown.len());
                out.push(SearchHit {
                    path: p.clone(),
                    rel: rel.clone(),
                    line: ln,
                    range: line_start + m.start()..line_start + m.end(),
                    text: shown,
                    hit: hs..he,
                });
                if out.len() >= limit {
                    return (out, true);
                }
            }
            line_start += line.len() + 1;
        }
    }
    (out, false)
}

