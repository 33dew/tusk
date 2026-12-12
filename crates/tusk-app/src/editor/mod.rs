mod element;
mod find;
mod multi;
mod fold;
mod lexer;

use std::ops::Range;
use std::path::PathBuf;
use std::sync::{Arc, RwLock};
use std::time::Duration;

use gpui::{
    App, Bounds, ClipboardItem, Context, CursorStyle, Entity, EntityInputHandler, EventEmitter, FocusHandle, Focusable, FontWeight,
    InteractiveElement, IntoElement, ModifiersChangedEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement,
    Pixels, Point, Render, ScrollDelta, ScrollEvent, SharedString, ShapedLine, Styled, Task, UTF16Selection, Window, anchored,
    deferred, div, point, prelude::FluentBuilder, px,
};
use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher, Utf32Str};
use tusk_git::GutterMark;
use tusk_php::{CompletionItem, CompletionKind, Diagnostic, Document, Hover, Index, Location, Resolver};
use tusk_text::{Buffer, EditKind, Point as TextPoint, Selection};

use crate::actions::*;
use crate::theme::{ActiveTheme, MONO_FONT, UI_FONT};
use crate::ui::{icon_sized, kbd, sym_badge};

pub use element::EditorElement;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditorMode {
    Full,
    SingleLine,
    MultiLine { min_rows: usize, max_rows: usize },
}

#[derive(Clone, Debug)]
pub enum EditorEvent {
    Edited,
    Saved,
    Submit,
    Cancel,
    Up,
    Down,
    OpenLocation(Location),
    Status(String),
    CursorMoved,
    LaravelGoto(crate::laravel_nav::Kind, String),
    ToggleBreakpoint(usize),
    AddMethod(tusk_php::MethodStub),
}

struct CompletionState {
    items: Vec<CompletionItem>,
    filtered: Vec<(usize, Vec<u32>)>,
    selected: usize,
    replace_start: usize,
    mode: CompletionMode,
    targets: Vec<Location>,
    fixes: Vec<Fix>,
}

#[derive(Clone)]
enum Fix {
    Import(String),
    Method(tusk_php::MethodStub),
    Optimize,
}

struct CopiedPhp {
    text: String,
    namespace: String,
    uses: Vec<(String, String)>,
}

static LAST_COPY: std::sync::Mutex<Option<CopiedPhp>> = std::sync::Mutex::new(None);

#[derive(Clone, Copy, PartialEq, Eq)]
enum CompletionMode {
    Php,
    Laravel,
    Path,
    Goto,
    Fix,
}

struct HoverState {
    info: Hover,
    position: Point<Pixels>,
}

pub(crate) struct Layout {
    pub bounds: Bounds<Pixels>,
    pub text_x: Pixels,
    pub line_height: Pixels,
    pub rows: Vec<usize>,
    pub gutter_w: Pixels,
    pub lines: Vec<ShapedLine>,
    pub maps: Vec<Option<Vec<usize>>>,
    pub char_width: Pixels,
    pub cursor: Option<Point<Pixels>>,
    pub scrollbar_x: Option<Pixels>,
}

type LexSpans = Arc<Vec<(Range<usize>, tusk_php::Kind)>>;

pub struct Editor {
    pub focus: FocusHandle,
    pub mode: EditorMode,
    pub path: Option<PathBuf>,
    pub buffer: Buffer,
    text: Arc<String>,
    text_version: u64,
    doc: Option<Document>,
    pub diagnostics: Vec<Diagnostic>,
    pub external: Vec<(usize, tusk_php::Severity, String)>,
    pub git_marks: Vec<(usize, GutterMark)>,
    base_text: Option<String>,
    sel: Selection,
    goal_x: Option<Pixels>,
    pub(crate) scroll: Point<Pixels>,
    marked: Option<Range<usize>>,
    pub placeholder: SharedString,
    pub index: Option<Arc<RwLock<Index>>>,
    completion: Option<CompletionState>,
    hover: Option<HoverState>,
    signature: Option<tusk_php::Signature>,
    hover_task: Option<Task<()>>,
    hover_anchor: Option<usize>,
    diag_hover: Option<(Vec<Diagnostic>, Point<Pixels>)>,
    diag_key: Option<Vec<Range<usize>>>,
    diag_task: Option<Task<()>>,
    link: Option<Range<usize>>,
    pub(crate) layout: Option<Layout>,
    selecting: bool,
    pub read_only: bool,
    pub(crate) autoscroll: bool,
    pub(crate) cursor_visible: bool,
    _blink: Option<Task<()>>,
    pub flash_row: Option<usize>,
    pub font_size: Pixels,
    pub line_height: Pixels,
    pub mono: bool,
    pub(crate) find: Option<find::FindState>,
    pub font_family: SharedString,
    pub tab_size: usize,
    pub use_tabs: bool,
    pub(crate) extra: Vec<Selection>,
    in_multi: bool,
    pub(crate) folds: Vec<(usize, usize)>,
    pub(crate) foldable: Vec<(usize, usize)>,
    lang: Option<lexer::Lang>,
    lex_cache: std::cell::RefCell<(u64, LexSpans)>,
    pub lenient: bool,
    pub breakpoints: Vec<usize>,
    pub exec_row: Option<usize>,
}

impl EventEmitter<EditorEvent> for Editor {}

impl Focusable for Editor {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

fn is_ident(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

impl Editor {
    pub fn new(mode: EditorMode, cx: &mut Context<Self>) -> Self {
        let full = mode == EditorMode::Full;
        let mut e = Self {
            focus: cx.focus_handle(),
            mode,
            path: None,
            buffer: Buffer::new(""),
            text: Arc::new(String::new()),
            text_version: 0,
            doc: None,
            diagnostics: Vec::new(),
            external: Vec::new(),
            git_marks: Vec::new(),
            base_text: None,
            sel: Selection::caret(0),
            goal_x: None,
            scroll: point(px(0.), px(0.)),
            marked: None,
            placeholder: SharedString::default(),
            index: None,
            completion: None,
            hover: None,
            signature: None,
            hover_task: None,
            hover_anchor: None,
            diag_hover: None,
            diag_key: None,
            diag_task: None,
            link: None,
            layout: None,
            selecting: false,
            read_only: false,
            autoscroll: false,
            cursor_visible: true,
            _blink: None,
            flash_row: None,
            font_size: px(13.),
            line_height: if full { px(20.) } else { px(18.) },
            mono: full,
            find: None,
            font_family: MONO_FONT.into(),
            tab_size: 4,
            use_tabs: false,
            extra: Vec::new(),
            in_multi: false,
            folds: Vec::new(),
            foldable: Vec::new(),
            lang: None,
            lenient: false,
            breakpoints: Vec::new(),
            exec_row: None,
            lex_cache: std::cell::RefCell::new((u64::MAX, Arc::new(Vec::new()))),
        };
        e.start_blink(cx);
        e
    }

    pub fn single_line(placeholder: &str, cx: &mut Context<Self>) -> Self {
        let mut e = Self::new(EditorMode::SingleLine, cx);
        e.placeholder = placeholder.to_string().into();
        e
    }

    pub fn open_file(path: PathBuf, content: &str, index: Arc<RwLock<Index>>, cx: &mut Context<Self>) -> Self {
        let mut e = Self::new(EditorMode::Full, cx);
        e.buffer = Buffer::new(content);
        e.lang = lexer::lang_for(&path);
        let is_php = path.extension().map(|x| x == "php").unwrap_or(false) && e.lang.is_none();
        if is_php {
            e.doc = Some(Document::new());
        }
        e.path = Some(path);
        e.index = Some(index);
        e.refresh_text();
        e
    }

    fn start_blink(&mut self, cx: &mut Context<Self>) {
        self._blink = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(530)).await;
                let ok = this
                    .update(cx, |e, cx| {
                        e.cursor_visible = !e.cursor_visible;
                        cx.notify();
                    })
                    .is_ok();
                if !ok {
                    break;
                }
            }
        }));
    }

    pub fn set_external(&mut self, items: Vec<(usize, tusk_php::Severity, String)>, cx: &mut Context<Self>) {
        self.external = items;
        self.merge_external();
        cx.notify();
    }

    fn merge_external(&mut self) {
        self.diagnostics.retain(|d| d.source != "PHPStan");
        let rows = self.buffer.line_count();
        for (line, severity, message) in &self.external {
            let row = line.saturating_sub(1);
            if row >= rows {
                continue;
            }
            let start = self.buffer.line_start(row);
            let text = self.buffer.line(row);
            let body = text.trim_end_matches(['\n', '\r']);
            let indent = body.len() - body.trim_start().len();
            let end = start + body.len();
            let s = (start + indent).min(end);
            self.diagnostics.push(Diagnostic { range: s..if end > s { end } else { (s + 1).min(self.buffer.len()) }, severity: *severity, message: message.clone(), source: "PHPStan" });
        }
    }

    pub fn is_php(&self) -> bool {
        self.doc.is_some()
    }

    pub fn text(&self) -> Arc<String> {
        self.text.clone()
    }

    pub fn set_text(&mut self, text: &str, cx: &mut Context<Self>) {
        let t = if self.mode == EditorMode::SingleLine { text.replace('\n', " ") } else { text.to_string() };
        self.buffer = Buffer::new(&t);
        self.sel = Selection::caret(self.buffer.len());
        self.text_version = u64::MAX;
        self.refresh_text();
        cx.notify();
    }

    pub fn selection(&self) -> Selection {
        self.sel
    }

    pub fn cursor_point(&self) -> TextPoint {
        self.buffer.offset_to_point(self.sel.head)
    }

    pub fn set_base_text(&mut self, base: Option<String>) {
        self.base_text = base;
        self.recompute_git_marks();
    }

    fn recompute_git_marks(&mut self) {
        self.git_marks = match &self.base_text {
            Some(b) => tusk_git::gutter_marks(b, &self.text),
            None => Vec::new(),
        };
    }

    fn refresh_text(&mut self) {
        let edits = self.buffer.take_edits();
        if self.text_version == self.buffer.version() && !self.text.is_empty() {
            return;
        }
        let text = self.buffer.text();
        if let Some(doc) = self.doc.as_mut() {
            for e in &edits {
                doc.edit(&tusk_php::syntax::tusk_edit::Edit {
                    start_byte: e.start_byte,
                    old_end_byte: e.old_end_byte,
                    new_end_byte: e.new_end_byte,
                    start: (e.start_point.row, e.start_point.column),
                    old_end: (e.old_end_point.row, e.old_end_point.column),
                    new_end: (e.new_end_point.row, e.new_end_point.column),
                });
            }
            doc.parse(&text);
            self.diagnostics = if self.lenient { Vec::new() } else { doc.diagnostics(&text) };
        }
        if self.mode == EditorMode::Full {
            self.foldable = fold::foldable_ranges(&text);
            let rows: Vec<(usize, usize, usize)> = edits.iter().map(|e| (e.start_point.row, e.old_end_point.row, e.new_end_point.row)).collect();
            self.adjust_folds(&rows);
        }
        self.text = Arc::new(text);
        self.diag_hover = None;
        self.diag_key = None;
        self.merge_external();
        self.text_version = self.buffer.version();
        if self.base_text.is_some() {
            self.recompute_git_marks();
        }
    }

    pub(crate) fn highlights(&self, range: Range<usize>) -> Vec<(Range<usize>, tusk_php::Kind)> {
        if let Some(d) = &self.doc {
            return d.highlights(&self.text, range);
        }
        let Some(lang) = self.lang else { return Vec::new() };
        let all = {
            let mut c = self.lex_cache.borrow_mut();
            if c.0 != self.text_version {
                *c = (self.text_version, Arc::new(lexer::highlight_all(lang, &self.text)));
            }
            c.1.clone()
        };
        let from = all.partition_point(|(r, _)| r.end <= range.start);
        all[from..].iter().take_while(|(r, _)| r.start < range.end).cloned().collect()
    }

    pub fn tree_symbols_at(&self, offset: usize) -> (Option<String>, Option<String>) {
        let (Some(doc), Some(index)) = (self.doc.as_ref(), self.index.as_ref()) else { return (None, None) };
        let Some(tree) = doc.tree() else { return (None, None) };
        let Ok(idx) = index.read() else { return (None, None) };
        let path = self.path.clone().unwrap_or_default();
        let r = Resolver::new(tree, &self.text, &idx, &path);
        r.scope_at(offset)
    }

    pub fn doc_tree(&self) -> Option<&tusk_php::Tree> {
        self.doc.as_ref()?.tree()
    }

    pub fn apply_changes(&mut self, changes: Vec<(Range<usize>, String)>, cx: &mut Context<Self>) {
        let head = self.sel.head;
        let mut shift: isize = 0;
        for (r, s) in &changes {
            if r.end <= head {
                shift += s.len() as isize - (r.end - r.start) as isize;
            }
        }
        let caret = (head as isize + shift).max(0) as usize;
        self.replace_with_sel(changes, Selection::caret(caret), EditKind::Other, cx);
    }

    pub fn extract_symbols(&self) -> Option<Vec<tusk_php::Symbol>> {
        let doc = self.doc.as_ref()?;
        let tree = doc.tree()?;
        let path = self.path.clone()?;
        Some(tusk_php::index::extract_from_tree(tree, &self.text, Arc::new(path), false))
    }

    fn after_edit(&mut self, cx: &mut Context<Self>) {
        if !self.in_multi {
            self.extra.clear();
        }
        self.refresh_text();
        self.goal_x = None;
        self.autoscroll = true;
        self.cursor_visible = true;
        self.hover = None;
        if self.signature.is_some() {
            self.refresh_signature();
        }
        if self.find.is_some() {
            self.recompute_find(cx);
        }
        cx.emit(EditorEvent::Edited);
        cx.notify();
    }

    fn set_sel(&mut self, sel: Selection, cx: &mut Context<Self>) {
        if !self.in_multi {
            self.extra.clear();
        }
        self.sel = Selection::new(self.buffer.clip(sel.anchor), self.buffer.clip(sel.head));
        self.autoscroll = true;
        self.cursor_visible = true;
        self.buffer.break_undo_group();
        if let Some(c) = &self.completion
            && (self.sel.head < c.replace_start || !self.sel.is_empty()) {
                self.completion = None;
            }
        if self.signature.is_some() {
            self.refresh_signature();
        }
        cx.emit(EditorEvent::CursorMoved);
        cx.notify();
    }

    pub fn select_range(&mut self, range: Range<usize>, cx: &mut Context<Self>) {
        self.completion = None;
        self.set_sel(Selection::new(range.start, range.end), cx);
        let row = self.buffer.offset_to_point(range.start).row;
        self.flash_row = Some(row);
        self.center_on_row(row);
    }

    pub fn go_to_line(&mut self, row: usize, col: usize, cx: &mut Context<Self>) {
        let off = self.buffer.point_to_offset(TextPoint::new(row, col));
        self.select_range(off..off, cx);
    }

    fn center_on_row(&mut self, row: usize) {
        self.unfold_row(row);
        let d = self.display_map().to_display(row);
        if let Some(l) = &self.layout {
            let h = l.bounds.size.height;
            let target = l.line_height * d as f32 - h / 2.;
            self.scroll.y = target.max(px(0.));
            self.autoscroll = false;
        } else {
            self.scroll.y = (self.line_height * d as f32 - px(300.)).max(px(0.));
            self.autoscroll = false;
        }
    }

    fn replace(&mut self, range: Range<usize>, text: &str, kind: EditKind, cx: &mut Context<Self>) {
        if self.read_only {
            return;
        }
        let text = if self.mode == EditorMode::SingleLine { text.replace('\n', " ") } else { text.to_string() };
        let before = self.sel;
        let after = Selection::caret(range.start + text.len());
        self.buffer.edit(range, &text, before, after, kind);
        self.sel = after;
        self.after_edit(cx);
    }

    fn replace_with_sel(&mut self, changes: Vec<(Range<usize>, String)>, after: Selection, kind: EditKind, cx: &mut Context<Self>) {
        if self.read_only {
            return;
        }
        let before = self.sel;
        self.buffer.edit_many(changes, before, after, kind);
        self.sel = Selection::new(self.buffer.clip(after.anchor), self.buffer.clip(after.head));
        self.after_edit(cx);
    }

    fn line_x(&self, row: usize, col: usize) -> Option<Pixels> {
        let l = self.layout.as_ref()?;
        let Ok(i) = l.rows.binary_search(&row) else {
            return Some(l.char_width * col as f32);
        };
        let dcol = map_col(&l.maps[i], col);
        Some(l.lines[i].x_for_index(dcol))
    }

    fn col_for_x(&self, row: usize, x: Pixels) -> usize {
        let line = self.buffer.line(row);
        if let Some(l) = &self.layout {
            if let Ok(i) = l.rows.binary_search(&row) {
                let d = l.lines[i].closest_index_for_x(x);
                return unmap_col(&l.maps[i], d).min(line.len());
            }
            let approx = (x / l.char_width).round() as usize;
            return tusk_text::floor_char_boundary(&line, approx.min(line.len()));
        }
        0
    }

    fn vertical(&mut self, delta: isize, extend: bool, cx: &mut Context<Self>) {
        if self.mode == EditorMode::SingleLine {
            if delta < 0 {
                cx.emit(EditorEvent::Up);
            } else {
                cx.emit(EditorEvent::Down);
            }
            return;
        }
        let p = self.buffer.offset_to_point(self.sel.head);
        let goal = self.goal_x.or_else(|| self.line_x(p.row, p.column)).unwrap_or(px(0.));
        let dm = self.display_map();
        let last = dm.total(self.buffer.line_count()).saturating_sub(1) as isize;
        let target_row = dm.to_display(p.row) as isize + delta;
        let head = if target_row < 0 {
            0
        } else if target_row > last {
            self.buffer.len()
        } else {
            let row = dm.to_row(target_row as usize);
            self.buffer.line_start(row) + self.col_for_x(row, goal)
        };
        let anchor = if extend { self.sel.anchor } else { head };
        let anchor = if !extend && !self.sel.is_empty() && delta != 0 { head } else { anchor };
        self.set_sel(Selection::new(anchor, head), cx);
        self.goal_x = Some(goal);
    }

    fn page_rows(&self) -> isize {
        self.layout.as_ref().map(|l| ((l.bounds.size.height / l.line_height) as isize - 2).max(1)).unwrap_or(30)
    }

    fn move_to(&mut self, offset: usize, extend: bool, cx: &mut Context<Self>) {
        let anchor = if extend { self.sel.anchor } else { offset };
        self.set_sel(Selection::new(anchor, offset), cx);
        self.goal_x = None;
    }

    fn smart_line_start(&self, offset: usize) -> usize {
        let p = self.buffer.offset_to_point(offset);
        let line = self.buffer.line(p.row);
        let indent = line.len() - line.trim_start().len();
        let start = self.buffer.line_start(p.row);
        if p.column == indent { start } else { start + indent }
    }

    fn move_left(&mut self, _: &MoveLeft, window: &mut Window, cx: &mut Context<Self>) {
        if self.multi(window, cx, |e, w, cx| e.move_left(&MoveLeft, w, cx)) {
            return;
        }
        if self.completion.is_some() {
            self.completion = None;
        }
        let to = if self.sel.is_empty() { self.buffer.prev_boundary(self.sel.head) } else { self.sel.start() };
        self.move_to(to, false, cx);
    }
    fn move_right(&mut self, _: &MoveRight, window: &mut Window, cx: &mut Context<Self>) {
        if self.multi(window, cx, |e, w, cx| e.move_right(&MoveRight, w, cx)) {
            return;
        }
        let to = if self.sel.is_empty() { self.buffer.next_boundary(self.sel.head) } else { self.sel.end() };
        self.move_to(to, false, cx);
    }
    fn move_up(&mut self, _: &MoveUp, window: &mut Window, cx: &mut Context<Self>) {
        if self.multi(window, cx, |e, w, cx| e.move_up(&MoveUp, w, cx)) {
            return;
        }
        if let Some(c) = self.completion.as_mut()
            && !c.filtered.is_empty() {
                c.selected = if c.selected == 0 { c.filtered.len() - 1 } else { c.selected - 1 };
                cx.notify();
                return;
            }
        self.vertical(-1, false, cx);
    }
    fn move_down(&mut self, _: &MoveDown, window: &mut Window, cx: &mut Context<Self>) {
        if self.multi(window, cx, |e, w, cx| e.move_down(&MoveDown, w, cx)) {
            return;
        }
        if let Some(c) = self.completion.as_mut()
            && !c.filtered.is_empty() {
                c.selected = (c.selected + 1) % c.filtered.len();
                cx.notify();
                return;
            }
        self.vertical(1, false, cx);
    }
    fn select_left(&mut self, _: &SelectLeft, window: &mut Window, cx: &mut Context<Self>) {
        if self.multi(window, cx, |e, w, cx| e.select_left(&SelectLeft, w, cx)) {
            return;
        }
        let to = self.buffer.prev_boundary(self.sel.head);
        self.move_to(to, true, cx);
    }
    fn select_right(&mut self, _: &SelectRight, window: &mut Window, cx: &mut Context<Self>) {
        if self.multi(window, cx, |e, w, cx| e.select_right(&SelectRight, w, cx)) {
            return;
        }
        let to = self.buffer.next_boundary(self.sel.head);
        self.move_to(to, true, cx);
    }
    fn select_up(&mut self, _: &SelectUp, window: &mut Window, cx: &mut Context<Self>) {
        if self.multi(window, cx, |e, w, cx| e.select_up(&SelectUp, w, cx)) {
            return;
        }
        self.vertical(-1, true, cx);
    }
    fn select_down(&mut self, _: &SelectDown, window: &mut Window, cx: &mut Context<Self>) {
        if self.multi(window, cx, |e, w, cx| e.select_down(&SelectDown, w, cx)) {
            return;
        }
        self.vertical(1, true, cx);
    }
    fn move_word_left(&mut self, _: &MoveWordLeft, window: &mut Window, cx: &mut Context<Self>) {
        if self.multi(window, cx, |e, w, cx| e.move_word_left(&MoveWordLeft, w, cx)) {
            return;
        }
        let to = self.buffer.prev_word_start(self.sel.head);
        self.move_to(to, false, cx);
    }
    fn move_word_right(&mut self, _: &MoveWordRight, window: &mut Window, cx: &mut Context<Self>) {
        if self.multi(window, cx, |e, w, cx| e.move_word_right(&MoveWordRight, w, cx)) {
            return;
        }
        let to = self.buffer.next_word_end(self.sel.head);
        self.move_to(to, false, cx);
    }
    fn select_word_left(&mut self, _: &SelectWordLeft, window: &mut Window, cx: &mut Context<Self>) {
        if self.multi(window, cx, |e, w, cx| e.select_word_left(&SelectWordLeft, w, cx)) {
            return;
        }
        let to = self.buffer.prev_word_start(self.sel.head);
        self.move_to(to, true, cx);
    }
    fn select_word_right(&mut self, _: &SelectWordRight, window: &mut Window, cx: &mut Context<Self>) {
        if self.multi(window, cx, |e, w, cx| e.select_word_right(&SelectWordRight, w, cx)) {
            return;
        }
        let to = self.buffer.next_word_end(self.sel.head);
        self.move_to(to, true, cx);
    }
    fn move_line_start(&mut self, _: &MoveLineStart, window: &mut Window, cx: &mut Context<Self>) {
        if self.multi(window, cx, |e, w, cx| e.move_line_start(&MoveLineStart, w, cx)) {
            return;
        }
        let to = self.smart_line_start(self.sel.head);
        self.move_to(to, false, cx);
    }
    fn move_line_end(&mut self, _: &MoveLineEnd, window: &mut Window, cx: &mut Context<Self>) {
        if self.multi(window, cx, |e, w, cx| e.move_line_end(&MoveLineEnd, w, cx)) {
            return;
        }
        let row = self.buffer.offset_to_point(self.sel.head).row;
        let to = self.buffer.line_end(row);
        self.move_to(to, false, cx);
    }
    fn select_line_start(&mut self, _: &SelectLineStart, window: &mut Window, cx: &mut Context<Self>) {
        if self.multi(window, cx, |e, w, cx| e.select_line_start(&SelectLineStart, w, cx)) {
            return;
        }
        let to = self.smart_line_start(self.sel.head);
        self.move_to(to, true, cx);
    }
    fn select_line_end(&mut self, _: &SelectLineEnd, window: &mut Window, cx: &mut Context<Self>) {
        if self.multi(window, cx, |e, w, cx| e.select_line_end(&SelectLineEnd, w, cx)) {
            return;
        }
        let row = self.buffer.offset_to_point(self.sel.head).row;
        let to = self.buffer.line_end(row);
        self.move_to(to, true, cx);
    }
    fn move_doc_start(&mut self, _: &MoveDocStart, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(0, false, cx);
    }
    fn move_doc_end(&mut self, _: &MoveDocEnd, _: &mut Window, cx: &mut Context<Self>) {
        let l = self.buffer.len();
        self.move_to(l, false, cx);
    }
    fn select_doc_start(&mut self, _: &SelectDocStart, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(0, true, cx);
    }
    fn select_doc_end(&mut self, _: &SelectDocEnd, _: &mut Window, cx: &mut Context<Self>) {
        let l = self.buffer.len();
        self.move_to(l, true, cx);
    }
    fn page_up(&mut self, _: &PageUp, _: &mut Window, cx: &mut Context<Self>) {
        let n = self.page_rows();
        self.scroll.y = (self.scroll.y - self.line_height * n as f32).max(px(0.));
        self.vertical(-n, false, cx);
    }
    fn page_down(&mut self, _: &PageDown, _: &mut Window, cx: &mut Context<Self>) {
        let n = self.page_rows();
        self.scroll.y += self.line_height * n as f32;
        self.vertical(n, false, cx);
    }
    fn select_all(&mut self, _: &SelectAll, _: &mut Window, cx: &mut Context<Self>) {
        let l = self.buffer.len();
        self.set_sel(Selection::new(0, l), cx);
    }
    fn select_word(&mut self, _: &SelectWord, _: &mut Window, cx: &mut Context<Self>) {
        let r = if self.sel.is_empty() {
            self.buffer.word_range_at(self.sel.head)
        } else {
            let p = self.buffer.offset_to_point(self.sel.start());
            let q = self.buffer.offset_to_point(self.sel.end());
            if p.row == q.row && (self.sel.start() > self.buffer.line_start(p.row) || self.sel.end() < self.buffer.line_end(p.row)) {
                self.buffer.line_start(p.row)..self.buffer.line_end(p.row)
            } else {
                0..self.buffer.len()
            }
        };
        self.set_sel(Selection::new(r.start, r.end), cx);
    }

    fn backspace(&mut self, _: &Backspace, window: &mut Window, cx: &mut Context<Self>) {
        if self.multi(window, cx, |e, w, cx| e.backspace(&Backspace, w, cx)) {
            return;
        }
        if !self.sel.is_empty() {
            let r = self.sel.range();
            self.replace(r, "", EditKind::Delete, cx);
            self.update_completion(cx);
            return;
        }
        let head = self.sel.head;
        if head == 0 {
            return;
        }
        let p = self.buffer.offset_to_point(head);
        let line = self.buffer.line(p.row);
        let before = &line[..p.column];
        if !before.is_empty() && before.chars().all(|c| c == ' ') && self.mode == EditorMode::Full {
            let n = if before.len().is_multiple_of(4) { 4 } else { before.len() % 4 };
            self.replace(head - n..head, "", EditKind::Delete, cx);
            return;
        }
        let prev = self.buffer.char_before(head);
        let next = self.buffer.char_at(head);
        if let (Some(a), Some(b)) = (prev, next)
            && matches!((a, b), ('(', ')') | ('[', ']') | ('{', '}') | ('"', '"') | ('\'', '\'')) {
                self.replace(head - 1..head + 1, "", EditKind::Delete, cx);
                return;
            }
        let to = self.buffer.prev_boundary(head);
        self.replace(to..head, "", EditKind::Delete, cx);
        self.update_completion(cx);
    }

    fn delete(&mut self, _: &Delete, window: &mut Window, cx: &mut Context<Self>) {
        if self.multi(window, cx, |e, w, cx| e.delete(&Delete, w, cx)) {
            return;
        }
        if !self.sel.is_empty() {
            let r = self.sel.range();
            self.replace(r, "", EditKind::Delete, cx);
            return;
        }
        let head = self.sel.head;
        let to = self.buffer.next_boundary(head);
        if to > head {
            self.replace(head..to, "", EditKind::Delete, cx);
        }
    }

    fn delete_word_left(&mut self, _: &DeleteWordLeft, window: &mut Window, cx: &mut Context<Self>) {
        if self.multi(window, cx, |e, w, cx| e.delete_word_left(&DeleteWordLeft, w, cx)) {
            return;
        }
        let r = if self.sel.is_empty() { self.buffer.prev_word_start(self.sel.head)..self.sel.head } else { self.sel.range() };
        self.replace(r, "", EditKind::Delete, cx);
        self.update_completion(cx);
    }

    fn delete_word_right(&mut self, _: &DeleteWordRight, window: &mut Window, cx: &mut Context<Self>) {
        if self.multi(window, cx, |e, w, cx| e.delete_word_right(&DeleteWordRight, w, cx)) {
            return;
        }
        let r = if self.sel.is_empty() { self.sel.head..self.buffer.next_word_end(self.sel.head) } else { self.sel.range() };
        self.replace(r, "", EditKind::Delete, cx);
    }

    fn newline(&mut self, _: &Newline, window: &mut Window, cx: &mut Context<Self>) {
        if self.multi(window, cx, |e, w, cx| e.newline(&Newline, w, cx)) {
            return;
        }
        if self.completion.as_ref().map(|c| !c.filtered.is_empty()).unwrap_or(false) {
            self.accept_completion(cx);
            return;
        }
        match self.mode {
            EditorMode::SingleLine => {
                cx.emit(EditorEvent::Submit);
                return;
            }
            EditorMode::MultiLine { .. } => {
                let r = self.sel.range();
                self.replace(r, "\n", EditKind::Other, cx);
                return;
            }
            EditorMode::Full => {}
        }
        let r = self.sel.range();
        let p = self.buffer.offset_to_point(r.start);
        let line = self.buffer.line(p.row);
        let indent = self.buffer.indent_of_line(p.row);
        let before = line[..p.column].trim_end();
        let prev = before.chars().last();
        let next = self.buffer.char_at(r.end);
        let trimmed = before.trim_start();
        if trimmed.starts_with("/**") || (trimmed.starts_with('*') && !trimmed.starts_with("*/")) {
            let base = if trimmed.starts_with("/**") { format!("{} ", indent) } else { indent.clone() };
            let insert = format!("\n{}* ", base);
            let closes = trimmed.starts_with("/**") && !self.text[r.end..].trim_start().starts_with('*');
            if closes {
                let full = format!("{}\n{}*/", insert, base);
                let caret = r.start + insert.len();
                self.replace_with_sel(vec![(r.clone(), full)], Selection::caret(caret), EditKind::Other, cx);
            } else {
                self.replace(r, &insert, EditKind::Other, cx);
            }
            return;
        }
        let opens = matches!(prev, Some('{') | Some('[') | Some('(')) || before.ends_with(':') && !before.ends_with("::");
        if opens {
            let inner = format!("{}{}", indent, self.indent_unit());
            let closing = matches!((prev, next), (Some('{'), Some('}')) | (Some('['), Some(']')) | (Some('('), Some(')')));
            if closing {
                let text = format!("\n{}\n{}", inner, indent);
                let caret = r.start + 1 + inner.len();
                self.replace_with_sel(vec![(r, text)], Selection::caret(caret), EditKind::Other, cx);
            } else {
                self.replace(r, &format!("\n{}", inner), EditKind::Other, cx);
            }
            return;
        }
        self.replace(r, &format!("\n{}", indent), EditKind::Other, cx);
    }

    fn newline_below(&mut self, _: &NewlineBelow, w: &mut Window, cx: &mut Context<Self>) {
        if self.mode != EditorMode::Full {
            self.newline(&Newline, w, cx);
            return;
        }
        let row = self.buffer.offset_to_point(self.sel.head).row;
        let end = self.buffer.line_end(row);
        let indent = self.buffer.indent_of_line(row);
        self.sel = Selection::caret(end);
        self.replace(end..end, &format!("\n{}", indent), EditKind::Other, cx);
    }

    fn indent_unit(&self) -> String {
        if self.use_tabs { "\t".to_string() } else { " ".repeat(self.tab_size.max(1)) }
    }

    fn selected_rows(&self) -> Range<usize> {
        let s = self.buffer.offset_to_point(self.sel.start());
        let e = self.buffer.offset_to_point(self.sel.end());
        let end_row = if e.column == 0 && e.row > s.row { e.row - 1 } else { e.row };
        s.row..end_row + 1
    }

    fn tab(&mut self, _: &Tab, window: &mut Window, cx: &mut Context<Self>) {
        if self.multi(window, cx, |e, w, cx| e.tab(&Tab, w, cx)) {
            return;
        }
        if self.completion.as_ref().map(|c| !c.filtered.is_empty()).unwrap_or(false) {
            self.accept_completion(cx);
            return;
        }
        if self.mode == EditorMode::SingleLine {
            return;
        }
        let rows = self.selected_rows();
        if rows.len() > 1 || (!self.sel.is_empty() && self.buffer.offset_to_point(self.sel.start()).row != self.buffer.offset_to_point(self.sel.end()).row) {
            let unit = self.indent_unit();
            let changes: Vec<(Range<usize>, String)> = rows.clone().filter(|r| !self.buffer.line(*r).trim().is_empty()).map(|r| {
                let s = self.buffer.line_start(r);
                (s..s, unit.clone())
            }).collect();
            let n = changes.len();
            let start = self.buffer.line_start(rows.start);
            let end = self.sel.end() + unit.len() * n;
            self.replace_with_sel(changes, Selection::new(start, end), EditKind::Other, cx);
            return;
        }
        let p = self.buffer.offset_to_point(self.sel.start());
        let r = self.sel.range();
        if self.use_tabs {
            self.replace(r, "\t", EditKind::Insert, cx);
        } else {
            let ts = self.tab_size.max(1);
            let n = ts - (p.column % ts);
            self.replace(r, &" ".repeat(n), EditKind::Insert, cx);
        }
    }

    fn outdent(&mut self, _: &Outdent, window: &mut Window, cx: &mut Context<Self>) {
        if self.multi(window, cx, |e, w, cx| e.outdent(&Outdent, w, cx)) {
            return;
        }
        let rows = self.selected_rows();
        let mut changes = Vec::new();
        let mut removed_before_head = 0;
        let head_row = self.buffer.offset_to_point(self.sel.head).row;
        for r in rows.clone() {
            let line = self.buffer.line(r);
            let n = line.chars().take(self.tab_size.max(1)).take_while(|c| *c == ' ').count();
            let n = if n == 0 && line.starts_with('\t') { 1 } else { n };
            if n > 0 {
                let s = self.buffer.line_start(r);
                changes.push((s..s + n, String::new()));
                if r <= head_row {
                    removed_before_head += n;
                }
            }
        }
        if changes.is_empty() {
            return;
        }
        let head = self.sel.head.saturating_sub(removed_before_head);
        let anchor = if self.sel.is_empty() { head } else { self.buffer.line_start(rows.start) };
        self.replace_with_sel(changes, Selection::new(anchor, head), EditKind::Other, cx);
    }

    fn undo(&mut self, _: &Undo, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(s) = self.buffer.undo() {
            self.sel = s;
            self.completion = None;
            self.after_edit(cx);
        }
    }

    fn redo(&mut self, _: &Redo, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(s) = self.buffer.redo() {
            self.sel = s;
            self.completion = None;
            self.after_edit(cx);
        }
    }

    fn copy(&mut self, _: &Copy, window: &mut Window, cx: &mut Context<Self>) {
        if self.multi_copy(false, window, cx) {
            return;
        }
        let text = if self.sel.is_empty() {
            let row = self.buffer.offset_to_point(self.sel.head).row;
            format!("{}\n", self.buffer.line(row))
        } else {
            self.buffer.slice(self.sel.range())
        };
        self.remember_copy(&text);
        cx.write_to_clipboard(ClipboardItem::new_string(text));
    }

    fn cut(&mut self, _: &Cut, window: &mut Window, cx: &mut Context<Self>) {
        if self.multi_copy(true, window, cx) {
            return;
        }
        if self.sel.is_empty() {
            if self.mode == EditorMode::SingleLine {
                return;
            }
            let row = self.buffer.offset_to_point(self.sel.head).row;
            let s = self.buffer.line_start(row);
            let e = if row + 1 < self.buffer.line_count() { self.buffer.line_start(row + 1) } else { self.buffer.len() };
            cx.write_to_clipboard(ClipboardItem::new_string(self.buffer.slice(s..e)));
            self.replace(s..e, "", EditKind::Other, cx);
        } else {
            let text = self.buffer.slice(self.sel.range());
            self.remember_copy(&text);
            cx.write_to_clipboard(ClipboardItem::new_string(text));
            let r = self.sel.range();
            self.replace(r, "", EditKind::Other, cx);
        }
    }

    fn paste(&mut self, _: &Paste, window: &mut Window, cx: &mut Context<Self>) {
        if self.multi_paste(window, cx) {
            return;
        }
        if let Some(text) = cx.read_from_clipboard().and_then(|i| i.text()) {
            let text = text.replace("\r\n", "\n");
            let r = self.sel.range();
            let imports = self.imports_for_paste(&text);
            let mut uses = String::new();
            let mut at = None;
            for fqn in &imports {
                if let Some((pos, t)) = self.use_insertion(fqn) {
                    if at.is_none() {
                        at = Some(pos);
                        uses.push_str(&t);
                    } else {
                        uses.push_str(&format!("use {fqn};\n"));
                    }
                }
            }
            match at.filter(|a| *a <= r.start) {
                Some(at) => {
                    let caret = r.start + text.len() + uses.len();
                    self.replace_with_sel(vec![(r, text), (at..at, uses)], Selection::caret(caret), EditKind::Other, cx);
                    cx.emit(EditorEvent::Status(format!("Added {} import{}", imports.len(), if imports.len() == 1 { "" } else { "s" })));
                }
                None => self.replace(r, &text, EditKind::Other, cx),
            }
        }
    }

    fn duplicate_line(&mut self, _: &DuplicateLine, _: &mut Window, cx: &mut Context<Self>) {
        if self.mode != EditorMode::Full {
            return;
        }
        if !self.sel.is_empty() {
            let t = self.buffer.slice(self.sel.range());
            let end = self.sel.end();
            let after = Selection::new(end, end + t.len());
            self.replace_with_sel(vec![(end..end, t)], after, EditKind::Other, cx);
            return;
        }
        let row = self.buffer.offset_to_point(self.sel.head).row;
        let line = self.buffer.line(row);
        let end = self.buffer.line_end(row);
        let head = self.sel.head + line.len() + 1;
        self.replace_with_sel(vec![(end..end, format!("\n{}", line))], Selection::caret(head), EditKind::Other, cx);
    }

    fn delete_line(&mut self, _: &DeleteLine, _: &mut Window, cx: &mut Context<Self>) {
        if self.mode == EditorMode::SingleLine {
            let r = 0..self.sel.head;
            self.replace(r, "", EditKind::Delete, cx);
            return;
        }
        let rows = self.selected_rows();
        let s = self.buffer.line_start(rows.start);
        let (s, e) = if rows.end < self.buffer.line_count() {
            (s, self.buffer.line_start(rows.end))
        } else if rows.start > 0 {
            (self.buffer.line_end(rows.start - 1), self.buffer.len())
        } else {
            (0, self.buffer.len())
        };
        self.replace(s..e, "", EditKind::Other, cx);
        let row = self.buffer.offset_to_point(self.sel.head).row;
        let col = self.buffer.indent_of_line(row).len();
        let off = self.buffer.line_start(row) + col;
        self.sel = Selection::caret(off.min(self.buffer.line_end(row)));
    }

    fn toggle_comment(&mut self, _: &ToggleComment, _: &mut Window, cx: &mut Context<Self>) {
        if self.mode != EditorMode::Full {
            return;
        }
        let rows = self.selected_rows();
        let lines: Vec<(usize, String)> = rows.clone().map(|r| (r, self.buffer.line(r))).collect();
        let non_empty: Vec<&(usize, String)> = lines.iter().filter(|(_, l)| !l.trim().is_empty()).collect();
        if non_empty.is_empty() {
            return;
        }
        let all_commented = non_empty.iter().all(|(_, l)| l.trim_start().starts_with("//"));
        let min_indent = non_empty.iter().map(|(_, l)| l.len() - l.trim_start().len()).min().unwrap_or(0);
        let mut changes = Vec::new();
        for (r, l) in &non_empty {
            let s = self.buffer.line_start(*r);
            if all_commented {
                let at = l.len() - l.trim_start().len();
                let n = if l[at..].starts_with("// ") { 3 } else { 2 };
                changes.push((s + at..s + at + n, String::new()));
            } else {
                changes.push((s + min_indent..s + min_indent, "// ".to_string()));
            }
        }
        let delta: isize = if all_commented { -(changes.iter().map(|(r, _)| r.len()).sum::<usize>() as isize) } else { 3 * changes.len() as isize };
        let single = rows.len() == 1;
        let after = if single && self.sel.is_empty() {
            let next_row = (rows.start + 1).min(self.buffer.line_count().saturating_sub(1));
            let probe = Selection::caret(0);
            let _ = probe;
            let off = (self.buffer.line_start(next_row) as isize + if next_row > rows.start { delta } else { 0 }) as usize;
            Selection::caret(off)
        } else {
            let start = self.buffer.line_start(rows.start);
            let end = (self.sel.end() as isize + delta).max(start as isize) as usize;
            Selection::new(start, end)
        };
        self.replace_with_sel(changes, after, EditKind::Other, cx);
        if single && self.sel.is_empty() {
            let row = self.buffer.offset_to_point(self.sel.head).row;
            let ind = self.buffer.indent_of_line(row).len();
            let off = self.buffer.line_start(row) + ind;
            self.sel = Selection::caret(off.min(self.buffer.line_end(row)));
        }
    }

    fn move_line(&mut self, up: bool, cx: &mut Context<Self>) {
        if self.mode != EditorMode::Full {
            return;
        }
        let rows = self.selected_rows();
        if (up && rows.start == 0) || (!up && rows.end >= self.buffer.line_count()) {
            return;
        }
        let block: Vec<String> = rows.clone().map(|r| self.buffer.line(r)).collect();
        let block_text = block.join("\n");
        let (other_row, s, e) = if up {
            (rows.start - 1, self.buffer.line_start(rows.start - 1), self.buffer.line_end(rows.end - 1))
        } else {
            (rows.end, self.buffer.line_start(rows.start), self.buffer.line_end(rows.end))
        };
        let other = self.buffer.line(other_row);
        let new_text = if up { format!("{}\n{}", block_text, other) } else { format!("{}\n{}", other, block_text) };
        let shift = other.len() + 1;
        let (a, h) = if up {
            (self.sel.anchor - shift, self.sel.head - shift)
        } else {
            (self.sel.anchor + shift, self.sel.head + shift)
        };
        self.replace_with_sel(vec![(s..e, new_text)], Selection::new(a, h), EditKind::Other, cx);
    }

    fn move_line_up(&mut self, _: &MoveLineUp, _: &mut Window, cx: &mut Context<Self>) {
        self.move_line(true, cx);
    }

    fn move_line_down(&mut self, _: &MoveLineDown, _: &mut Window, cx: &mut Context<Self>) {
        self.move_line(false, cx);
    }

    fn escape(&mut self, _: &Escape, _: &mut Window, cx: &mut Context<Self>) {
        if self.completion.take().is_some() || self.hover.take().is_some() || self.signature.take().is_some() {
            cx.notify();
            return;
        }
        if !self.extra.is_empty() {
            self.extra.clear();
            cx.notify();
            return;
        }
        if !self.sel.is_empty() {
            let h = self.sel.head;
            self.set_sel(Selection::caret(h), cx);
            return;
        }
        if self.find.take().is_some() {
            cx.notify();
            return;
        }
        cx.emit(EditorEvent::Cancel);
    }

    pub fn save(&mut self, cx: &mut Context<Self>) -> anyhow::Result<()> {
        let Some(path) = self.path.clone() else { return Ok(()) };
        let mut text = self.buffer.text_for_save();
        if !text.is_empty() && !text.ends_with('\n') && self.mode == EditorMode::Full {
            text.push('\n');
            let l = self.buffer.len();
            let sel = self.sel;
            self.buffer.edit(l..l, "\n", sel, sel, EditKind::Other);
            self.refresh_text();
        }
        std::fs::write(&path, text)?;
        self.buffer.mark_saved();
        cx.emit(EditorEvent::Saved);
        cx.notify();
        Ok(())
    }

    fn save_action(&mut self, _: &Save, _: &mut Window, cx: &mut Context<Self>) {
        if self.path.is_none() {
            cx.propagate();
            return;
        }
        if let Err(e) = self.save(cx) {
            cx.emit(EditorEvent::Status(format!("Could not save: {e}")));
        }
    }

    pub fn is_dirty(&self) -> bool {
        self.buffer.is_dirty()
    }

    pub fn reload_from_disk(&mut self, content: &str, cx: &mut Context<Self>) {
        let sel = self.sel;
        self.buffer.replace_all(content);
        self.buffer.mark_saved();
        self.sel = Selection::new(self.buffer.clip(sel.anchor), self.buffer.clip(sel.head));
        self.refresh_text();
        if self.find.is_some() {
            self.recompute_find(cx);
        }
        cx.notify();
    }

    pub fn sync_text(&mut self, content: &str, cx: &mut Context<Self>) {
        let sel = self.sel;
        self.buffer.replace_all(content);
        self.sel = Selection::new(self.buffer.clip(sel.anchor), self.buffer.clip(sel.head));
        self.refresh_text();
        if self.find.is_some() {
            self.recompute_find(cx);
        }
        cx.notify();
    }

    fn resolver_run<R>(&self, f: impl FnOnce(&Resolver) -> R) -> Option<R> {
        let doc = self.doc.as_ref()?;
        let tree = doc.tree()?;
        let index = self.index.as_ref()?;
        let idx = index.read().ok()?;
        let path = self.path.clone().unwrap_or_default();
        let r = Resolver::new(tree, &self.text, &idx, &path);
        Some(f(&r))
    }

    pub fn go_to_definition_at(&mut self, offset: usize, cx: &mut Context<Self>) {
        let locs = self.resolver_run(|r| r.definition(offset)).unwrap_or_default();
        if locs.len() > 1 {
            self.choose_declaration(offset, locs, cx);
            return;
        }
        match locs.first() {
            Some(loc) => {
                if Some(&loc.path) == self.path.as_ref() {
                    let r = loc.range.clone();
                    self.select_range(r.start..r.start, cx);
                    cx.emit(EditorEvent::OpenLocation(loc.clone()));
                } else {
                    cx.emit(EditorEvent::OpenLocation(loc.clone()));
                }
            }
            None => match crate::laravel_nav::call_at(&self.text, offset) {
                Some((k, v)) => cx.emit(EditorEvent::LaravelGoto(k, v)),
                None => {
                    let msg = match self.resolver_run(|r| r.missing_class(offset)).flatten() {
                        Some(fqn) if fqn.contains('\\') => {
                            format!("{fqn} is not indexed. Is vendor/ installed? Run composer install")
                        }
                        Some(fqn) => format!("Class {fqn} not found in the project"),
                        None => "Cannot find declaration to go to".into(),
                    };
                    cx.emit(EditorEvent::Status(msg));
                }
            },
        }
    }

    fn choose_declaration(&mut self, offset: usize, locs: Vec<Location>, cx: &mut Context<Self>) {
        let root = crate::laravel_nav::project_root(self.path.as_deref().unwrap_or(std::path::Path::new("")));
        let mut locs = locs;
        locs.sort_by_key(|l| l.path.components().any(|c| c.as_os_str() == "vendor"));
        let labels = self.resolver_run(|r| locs.iter().map(|l| r.label_of(l)).collect::<Vec<_>>()).unwrap_or_default();
        let items: Vec<CompletionItem> = locs
            .iter()
            .zip(labels)
            .map(|(l, label)| {
                let rel = root.as_deref().and_then(|r| l.path.strip_prefix(r).ok()).unwrap_or(&l.path).to_string_lossy().to_string();
                let rel = match rel.strip_prefix("vendor/") {
                    Some(v) => {
                        let pkg: Vec<&str> = v.splitn(3, '/').collect();
                        let file = rel.rsplit('/').next().unwrap_or(&rel);
                        if pkg.len() == 3 { format!("{}/{} · {file}", pkg[0], pkg[1]) } else { rel.clone() }
                    }
                    None => rel,
                };
                CompletionItem {
                    insert: String::new(),
                    label,
                    kind: CompletionKind::Method,
                    detail: format!("{rel}:{}", l.line + 1),
                    doc: None,
                    source: String::new(),
                    auto_import: None,
                }
            })
            .collect();
        self.select_range(offset..offset, cx);
        self.completion = Some(CompletionState { items, filtered: Vec::new(), selected: 0, replace_start: offset, mode: CompletionMode::Goto, targets: locs, fixes: Vec::new() });
        self.filter_completion();
        cx.emit(EditorEvent::Status("Type unknown here, choose a declaration".into()));
        cx.notify();
    }

    fn go_to_implementation(&mut self, _: &GoToImplementation, _: &mut Window, cx: &mut Context<Self>) {
        let h = self.sel.head;
        let locs = self.resolver_run(|r| r.implementations(h)).unwrap_or_default();
        match locs.len() {
            0 => cx.emit(EditorEvent::Status("No implementations found".into())),
            1 => cx.emit(EditorEvent::OpenLocation(locs[0].clone())),
            n => {
                self.choose_declaration(h, locs, cx);
                cx.emit(EditorEvent::Status(format!("{n} implementations")));
            }
        }
    }

    fn optimize_imports(&mut self, _: &OptimizeImports, _: &mut Window, cx: &mut Context<Self>) {
        self.run_optimize_imports(cx);
    }

    fn run_optimize_imports(&mut self, cx: &mut Context<Self>) {
        let Some(Some((range, new))) = self.doc.as_ref().and_then(|d| d.tree()).map(|t| tusk_php::imports::optimize(t, &self.text)) else {
            cx.emit(EditorEvent::Status("Imports are already optimized".into()));
            return;
        };
        let head = self.sel.head;
        let removed = range.len() as isize - new.len() as isize;
        let head = if head >= range.end { (head as isize - removed).max(0) as usize } else if head > range.start { range.start } else { head };
        self.replace_with_sel(vec![(range, new)], Selection::caret(head), EditKind::Other, cx);
        cx.emit(EditorEvent::Status("Imports optimized".into()));
    }

    fn show_fixes(&mut self, _: &ShowFixes, _: &mut Window, cx: &mut Context<Self>) {
        if !self.is_php() {
            return;
        }
        let h = self.sel.head;
        let (imports, method) = self.resolver_run(|r| (r.import_candidates(h), r.missing_method(h))).unwrap_or((None, None));
        let optimize = self.doc.as_ref().and_then(|d| d.tree()).and_then(|t| tusk_php::imports::optimize(t, &self.text)).is_some();
        let mut fixes: Vec<(Fix, CompletionItem)> = Vec::new();
        let item = |label: String, kind: CompletionKind, detail: String| CompletionItem { insert: String::new(), label, kind, detail, doc: None, source: String::new(), auto_import: None };
        if let Some((_, fqns)) = imports {
            for f in fqns {
                fixes.push((Fix::Import(f.clone()), item(format!("Import {f}"), CompletionKind::Class, "use".into())));
            }
        }
        if let Some(m) = method {
            let short = m.class.rsplit('\\').next().unwrap_or(&m.class).to_string();
            let label = format!("Create {}method {}() in {short}", if m.is_static { "static " } else { "" }, m.name);
            fixes.push((Fix::Method(m), item(label, CompletionKind::Method, String::new())));
        }
        if optimize {
            fixes.push((Fix::Optimize, item("Optimize imports".into(), CompletionKind::Keyword, "⌃⌥O".into())));
        }
        if fixes.is_empty() {
            cx.emit(EditorEvent::Status("No quick fixes here".into()));
            return;
        }
        let (fixes, items): (Vec<Fix>, Vec<CompletionItem>) = fixes.into_iter().unzip();
        self.completion = Some(CompletionState { items, filtered: Vec::new(), selected: 0, replace_start: h, mode: CompletionMode::Fix, targets: Vec::new(), fixes });
        self.filter_completion();
        cx.notify();
    }

    fn apply_fix(&mut self, fix: Fix, cx: &mut Context<Self>) {
        match fix {
            Fix::Import(fqn) => {
                if let Some((at, text)) = self.use_insertion(&fqn) {
                    let head = self.sel.head;
                    let head = if at <= head { head + text.len() } else { head };
                    self.replace_with_sel(vec![(at..at, text)], Selection::caret(head), EditKind::Other, cx);
                    cx.emit(EditorEvent::Status(format!("Imported {fqn}")));
                }
            }
            Fix::Method(stub) => {
                if self.path.as_deref() == Some(stub.path.as_path()) {
                    self.add_method(&stub, cx);
                } else {
                    cx.emit(EditorEvent::AddMethod(stub));
                }
            }
            Fix::Optimize => self.run_optimize_imports(cx),
        }
    }

    pub fn add_method(&mut self, stub: &tusk_php::MethodStub, cx: &mut Context<Self>) {
        let Some(syms) = self.extract_symbols() else { return };
        let Some(class) = syms.iter().find(|s| s.kind.is_class_like() && s.fqn.eq_ignore_ascii_case(&stub.class)) else {
            cx.emit(EditorEvent::Status(format!("Cannot find class {} in this file", stub.class)));
            return;
        };
        let Some((at, text, caret)) = tusk_php::method_insertion(&self.text, class, stub) else { return };
        self.replace_with_sel(vec![(at..at, text)], Selection::caret(at + caret), EditKind::Other, cx);
        self.select_range(at + caret..at + caret, cx);
        cx.emit(EditorEvent::Status(format!("Created {}()", stub.name)));
    }

    fn remember_copy(&self, text: &str) {
        let ctx = if self.is_php() { self.resolver_run(|r| (r.ctx.namespace.clone(), r.ctx.uses.iter().map(|(a, f)| (a.clone(), f.clone())).collect::<Vec<_>>())) } else { None };
        if let Ok(mut g) = LAST_COPY.lock() {
            *g = ctx.map(|(namespace, uses)| CopiedPhp { text: text.to_string(), namespace, uses });
        }
    }

    fn imports_for_paste(&self, text: &str) -> Vec<String> {
        if !self.is_php() {
            return Vec::new();
        }
        let Ok(g) = LAST_COPY.lock() else { return Vec::new() };
        let Some(c) = g.as_ref().filter(|c| c.text == text) else { return Vec::new() };
        let word = regex::Regex::new(r"(?:^|[^\\$\w>:])([A-Z][A-Za-z0-9_]*)\b").unwrap();
        let names: std::collections::BTreeSet<String> = word.captures_iter(text).map(|m| m[1].to_string()).collect();
        let mut out: Vec<String> = Vec::new();
        self.resolver_run(|r| {
            for name in &names {
                let lower = name.to_ascii_lowercase();
                let fqn = match c.uses.iter().find(|(a, _)| a.eq_ignore_ascii_case(&lower)) {
                    Some((_, f)) => f.clone(),
                    None if !c.namespace.is_empty() => format!("{}\\{name}", c.namespace),
                    None => continue,
                };
                if r.index.class(&fqn).is_none() || r.ctx.resolve_class(name).eq_ignore_ascii_case(&fqn) {
                    continue;
                }
                if r.ctx.uses.contains_key(&lower) {
                    continue;
                }
                out.push(fqn);
            }
        });
        out
    }

    fn refresh_signature(&mut self) {
        let head = self.sel.head;
        self.signature = if self.is_php() && self.sel.is_empty() { self.resolver_run(|r| r.signature(head)).flatten() } else { None };
    }

    fn blade_var_completion(&mut self, cx: &mut Context<Self>) -> bool {
        let head = self.sel.head;
        let before = &self.text[..head];
        let word = before.chars().rev().take_while(|c| is_ident(*c)).count();
        let start = head - word;
        if !before[..start].ends_with('$') {
            return false;
        }
        let (Some(path), Some(root)) = (self.path.clone(), self.path.as_deref().and_then(crate::laravel_nav::project_root)) else { return false };
        let items: Vec<CompletionItem> = crate::laravel_nav::blade_vars(&root, &path, &self.text)
            .into_iter()
            .filter(|(n, _)| !(word > 0 && before[start..].eq(n.as_str())))
            .map(|(n, src)| CompletionItem { insert: format!("${n}"), label: format!("${n}"), kind: CompletionKind::Variable, detail: String::new(), doc: None, source: src, auto_import: None })
            .collect();
        if items.is_empty() {
            return false;
        }
        self.completion = Some(CompletionState { items, filtered: Vec::new(), selected: 0, replace_start: start - 1, mode: CompletionMode::Laravel, targets: Vec::new(), fixes: Vec::new() });
        self.filter_completion();
        if self.completion.as_ref().is_some_and(|c| c.filtered.is_empty()) {
            self.completion = None;
        }
        cx.notify();
        true
    }

    fn go_to_definition(&mut self, _: &GoToDefinition, _: &mut Window, cx: &mut Context<Self>) {
        let h = self.sel.head;
        self.go_to_definition_at(h, cx);
    }

    fn show_completions(&mut self, _: &ShowCompletions, _: &mut Window, cx: &mut Context<Self>) {
        self.open_completion(true, cx);
    }

    fn laravel_completion(&mut self, explicit: bool, cx: &mut Context<Self>) -> bool {
        if !self.sel.is_empty() || !(self.is_php() || self.lang == Some(lexer::Lang::Blade)) {
            return false;
        }
        let head = self.sel.head;
        let Some((kind, range)) = crate::laravel_nav::arg_at(&self.text, head) else { return false };
        let Some(root) = self.path.as_deref().and_then(crate::laravel_nav::project_root) else { return false };
        let ck = match kind {
            crate::laravel_nav::Kind::View | crate::laravel_nav::Kind::Component => CompletionKind::Class,
            crate::laravel_nav::Kind::Route => CompletionKind::Function,
            _ => CompletionKind::Constant,
        };
        let items: Vec<CompletionItem> = crate::laravel_nav::candidates(&root, &kind)
            .into_iter()
            .map(|(label, src)| CompletionItem { insert: label.clone(), label, kind: ck, detail: String::new(), doc: None, source: src, auto_import: None })
            .collect();
        if items.is_empty() {
            return false;
        }
        self.completion = Some(CompletionState { items, filtered: Vec::new(), selected: 0, replace_start: range.start, mode: CompletionMode::Laravel, targets: Vec::new(), fixes: Vec::new() });
        self.filter_completion();
        if !explicit && self.completion.as_ref().map(|c| c.filtered.is_empty()).unwrap_or(true) {
            self.completion = None;
        }
        cx.notify();
        true
    }

    fn is_path_file(&self) -> bool {
        self.path.as_deref().is_some_and(crate::path_complete::applies_to)
    }

    fn path_completion(&mut self, explicit: bool, cx: &mut Context<Self>) {
        self.completion = None;
        let head = self.sel.head;
        let line_start = self.text[..head].rfind('\n').map(|i| i + 1).unwrap_or(0);
        let base = self.path.as_deref().and_then(|p| p.parent()).map(|p| p.to_path_buf());
        if let (true, Some(q), Some(base)) = (self.sel.is_empty(), crate::path_complete::query(&self.text[line_start..head]), base) {
            let items: Vec<CompletionItem> = crate::path_complete::entries(&base, &q.dir)
                .into_iter()
                .map(|(name, is_dir)| {
                    let label = if is_dir { format!("{name}/") } else { name };
                    let kind = if is_dir { CompletionKind::Folder } else { CompletionKind::File };
                    CompletionItem { insert: label.clone(), label, kind, detail: String::new(), doc: None, source: String::new(), auto_import: None }
                })
                .collect();
            if !items.is_empty() {
                self.completion = Some(CompletionState { items, filtered: Vec::new(), selected: 0, replace_start: head - q.partial_len, mode: CompletionMode::Path, targets: Vec::new(), fixes: Vec::new() });
                self.filter_completion();
                if !explicit && self.completion.as_ref().is_some_and(|c| c.filtered.is_empty()) {
                    self.completion = None;
                }
            }
        }
        cx.notify();
    }

    fn open_completion(&mut self, explicit: bool, cx: &mut Context<Self>) {
        if self.is_path_file() {
            self.path_completion(explicit, cx);
            return;
        }
        if self.laravel_completion(explicit, cx) {
            return;
        }
        if !self.is_php() || !self.sel.is_empty() {
            return;
        }
        let head = self.sel.head;
        let Some(c) = self.resolver_run(|r| r.completions(head)) else { return };
        if c.items.is_empty() && !explicit {
            self.completion = None;
            cx.notify();
            return;
        }
        self.completion = Some(CompletionState { items: c.items, filtered: Vec::new(), selected: 0, replace_start: c.replace.start, mode: CompletionMode::Php, targets: Vec::new(), fixes: Vec::new() });
        self.filter_completion();
        if !explicit && self.completion.as_ref().map(|c| c.filtered.is_empty()).unwrap_or(true) {
            self.completion = None;
        }
        cx.notify();
    }

    fn filter_completion(&mut self) {
        let head = self.sel.head;
        let Some(c) = self.completion.as_mut() else { return };
        let prefix = self.text.get(c.replace_start..head).unwrap_or("").to_string();
        let mut matcher = Matcher::new(Config::DEFAULT);
        let pattern = Pattern::parse(prefix.trim_start_matches('$'), CaseMatching::Smart, Normalization::Smart);
        let mut scored: Vec<(usize, u32, Vec<u32>)> = Vec::new();
        let mut buf = Vec::new();
        for (i, item) in c.items.iter().enumerate() {
            let label = item.label.trim_start_matches('$');
            if prefix.trim_start_matches('$').is_empty() {
                scored.push((i, 0, Vec::new()));
                continue;
            }
            let hay = Utf32Str::new(label, &mut buf);
            let mut idx = Vec::new();
            if let Some(score) = pattern.indices(hay, &mut matcher, &mut idx) {
                let bonus = if label.to_ascii_lowercase().starts_with(&prefix.trim_start_matches('$').to_ascii_lowercase()) { 1000 } else { 0 };
                let off = if item.label.starts_with('$') && !label.is_empty() { 1 } else { 0 };
                scored.push((i, score + bonus, idx.into_iter().map(|x| x + off).collect()));
            }
        }
        let kind_rank = |k: CompletionKind| match k {
            CompletionKind::Variable => 0,
            CompletionKind::Method | CompletionKind::Property => 1,
            CompletionKind::Constant => 2,
            CompletionKind::Class => 3,
            CompletionKind::Function => 4,
            CompletionKind::Keyword => 5,
            CompletionKind::Folder => 6,
            CompletionKind::File => 7,
        };
        let keep_order = c.mode == CompletionMode::Path;
        scored.sort_by(|a, b| {
            if keep_order {
                return b.1.cmp(&a.1).then(a.0.cmp(&b.0));
            }
            b.1.cmp(&a.1)
                .then(kind_rank(c.items[a.0].kind).cmp(&kind_rank(c.items[b.0].kind)))
                .then(c.items[a.0].label.len().cmp(&c.items[b.0].label.len()))
        });
        scored.truncate(200);
        c.filtered = scored.into_iter().map(|(i, _, idx)| (i, idx)).collect();
        c.selected = c.selected.min(c.filtered.len().saturating_sub(1));
    }

    fn update_completion(&mut self, cx: &mut Context<Self>) {
        let Some(c) = &self.completion else { return };
        if matches!(c.mode, CompletionMode::Goto | CompletionMode::Fix) {
            if self.sel.head != c.replace_start || !self.sel.is_empty() {
                self.completion = None;
                cx.notify();
            }
            return;
        }
        if c.mode == CompletionMode::Path {
            self.path_completion(false, cx);
            return;
        }
        let head = self.sel.head;
        if head < c.replace_start {
            self.completion = None;
            cx.notify();
            return;
        }
        let between = self.text.get(c.replace_start..head).unwrap_or("");
        let lv = c.mode == CompletionMode::Laravel;
        if between.chars().any(|ch| !(is_ident(ch) || ch == '$' || ch == '\\' || (lv && matches!(ch, '.' | '-' | '/' | ':' | ' ')))) {
            self.completion = None;
            cx.notify();
            return;
        }
        self.filter_completion();
        if self.completion.as_ref().map(|c| c.filtered.is_empty()).unwrap_or(false) {
            self.completion = None;
        }
        cx.notify();
    }

    fn accept_completion(&mut self, cx: &mut Context<Self>) {
        let Some(c) = self.completion.take() else { return };
        let Some((i, _)) = c.filtered.get(c.selected) else { return };
        if c.mode == CompletionMode::Goto {
            if let Some(loc) = c.targets.get(*i) {
                cx.emit(EditorEvent::OpenLocation(loc.clone()));
            }
            cx.notify();
            return;
        }
        if c.mode == CompletionMode::Fix {
            if let Some(f) = c.fixes.get(*i).cloned() {
                self.apply_fix(f, cx);
            }
            cx.notify();
            return;
        }
        let item = c.items[*i].clone();
        let head = self.sel.head;
        let mut end = head;
        while let Some(ch) = self.buffer.char_at(end) {
            let extra = match c.mode {
                CompletionMode::Php | CompletionMode::Goto | CompletionMode::Fix => false,
                CompletionMode::Laravel => matches!(ch, '.' | '-' | '/' | ':'),
                CompletionMode::Path => crate::path_complete::is_path_char(ch) && ch != '/',
            };
            if is_ident(ch) || extra {
                end += ch.len_utf8();
            } else {
                break;
            }
        }
        let mut insert = item.insert.clone();
        let next = self.buffer.char_at(end);
        let mut caret_back = 0;
        if insert.ends_with("()") {
            if next == Some('(') {
                insert.truncate(insert.len() - 2);
            } else if !item.detail.starts_with("()") {
                caret_back = 1;
            }
        }
        let mut changes = vec![(c.replace_start..end, insert.clone())];
        let mut shift = 0;
        if let Some(fqn) = item.auto_import.as_ref()
            && let Some((at, text)) = self.use_insertion(fqn) {
                shift = text.len();
                changes.push((at..at, text));
            }
        let caret = c.replace_start + insert.len() - caret_back + shift;
        self.replace_with_sel(changes, Selection::caret(caret), EditKind::Other, cx);
        if c.mode == CompletionMode::Path && insert.ends_with('/') {
            self.path_completion(false, cx);
        }
    }

    fn use_insertion(&self, fqn: &str) -> Option<(usize, String)> {
        let text = &self.text;
        let mut last_use_end = None;
        let mut ns_end = None;
        let mut php_tag_end = None;
        let mut offset = 0;
        for line in text.split_inclusive('\n') {
            let t = line.trim_start();
            if t.starts_with("<?php") && php_tag_end.is_none() {
                php_tag_end = Some(offset + line.len());
            }
            if t.starts_with("namespace ") && ns_end.is_none() {
                ns_end = Some(offset + line.len());
            }
            if t.starts_with("use ") && !line.starts_with(' ') && !line.starts_with('\t') {
                if t.to_ascii_lowercase().contains(&format!("{};", fqn.to_ascii_lowercase())) {
                    return None;
                }
                last_use_end = Some(offset + line.len());
            }
            if t.starts_with("class ") || t.starts_with("final ") || t.starts_with("abstract ") || t.starts_with("function ") || t.starts_with("interface ") || t.starts_with("trait ") || t.starts_with("enum ") || t.starts_with("readonly ") {
                break;
            }
            offset += line.len();
        }
        if let Some(at) = last_use_end {
            return Some((at, format!("use {};\n", fqn)));
        }
        if let Some(at) = ns_end {
            return Some((at, format!("\nuse {};\n", fqn)));
        }
        php_tag_end.map(|at| (at, format!("\nuse {};\n", fqn)))
    }

    fn insert_typed(&mut self, text: &str, range: Option<Range<usize>>, cx: &mut Context<Self>) {
        let mut range = range.unwrap_or(self.sel.range());
        if self.read_only {
            return;
        }
        let single_char = text.chars().count() == 1;
        if single_char && self.mode == EditorMode::Full && range == self.sel.range() {
            let ch = text.chars().next().unwrap();
            let next = self.buffer.char_at(range.end);
            let prev = self.buffer.char_before(range.start);
            if matches!(ch, ')' | ']' | '}' | '"' | '\'') && self.sel.is_empty() && next == Some(ch) {
                let to = range.end + 1;
                self.move_to(to, false, cx);
                return;
            }
            let pair = match ch {
                '(' => Some(')'),
                '[' => Some(']'),
                '{' => Some('}'),
                '"' => Some('"'),
                '\'' => Some('\''),
                _ => None,
            };
            if let Some(close) = pair {
                if !self.sel.is_empty() {
                    let inner = self.buffer.slice(range.clone());
                    let after = Selection::new(range.start + 1, range.start + 1 + inner.len());
                    self.replace_with_sel(vec![(range, format!("{}{}{}", ch, inner, close))], after, EditKind::Other, cx);
                    return;
                }
                let next_ok = next.map(|c| c.is_whitespace() || matches!(c, ')' | ']' | '}' | ',' | ';')).unwrap_or(true);
                let quote = ch == '"' || ch == '\'';
                let prev_ok = !quote || prev.map(|c| !is_ident(c) && c != ch).unwrap_or(true);
                if next_ok && prev_ok {
                    let at = range.start;
                    self.replace_with_sel(vec![(range, format!("{}{}", ch, close))], Selection::caret(at + 1), EditKind::Insert, cx);
                    self.after_typed(ch, cx);
                    return;
                }
            }
            if ch == '}' && self.sel.is_empty() {
                let p = self.buffer.offset_to_point(range.start);
                let line = self.buffer.line(p.row);
                let before = &line[..p.column];
                if before.len() >= 4 && before.chars().all(|c| c == ' ') {
                    range = range.start - 4..range.end;
                }
            }
        }
        let kind = if single_char { EditKind::Insert } else { EditKind::Other };
        self.replace(range, text, kind, cx);
        if let Some(ch) = text.chars().last()
            && single_char {
                self.after_typed(ch, cx);
            }
    }

    fn after_typed(&mut self, ch: char, cx: &mut Context<Self>) {
        if self.is_path_file() {
            if crate::path_complete::is_path_char(ch) || ch == '!' {
                self.path_completion(false, cx);
            } else if self.completion.is_some() {
                self.completion = None;
                cx.notify();
            }
            return;
        }
        if self.completion.as_ref().is_some_and(|c| c.mode == CompletionMode::Laravel) {
            self.update_completion(cx);
            if self.completion.is_some() {
                return;
            }
        }
        if (ch == '\'' || ch == '"' || ch == '-' || ch == '.' || is_ident(ch)) && self.laravel_completion(false, cx) {
            return;
        }
        if self.lang == Some(lexer::Lang::Blade) && (ch == '$' || is_ident(ch)) && self.completion.is_none() && self.blade_var_completion(cx) {
            return;
        }
        if self.is_php() && matches!(ch, '(' | ',' | ')') {
            let had = self.signature.clone();
            self.refresh_signature();
            if had != self.signature {
                cx.notify();
            }
        }
        if !self.is_php() {
            return;
        }
        if self.completion.is_some() {
            self.update_completion(cx);
            if self.completion.is_some() {
                return;
            }
        }
        let head = self.sel.head;
        let before = &self.text[..head];
        if before.ends_with("->") || before.ends_with("::") {
            self.open_completion(false, cx);
            return;
        }
        if is_ident(ch) || ch == '$' {
            let word_len = before.chars().rev().take_while(|c| is_ident(*c) || *c == '$').count();
            if word_len >= 1 {
                self.open_completion(false, cx);
            }
        }
    }

    pub(crate) fn offset_for_position(&self, pos: Point<Pixels>) -> usize {
        let Some(l) = &self.layout else { return 0 };
        let rel_y = pos.y - l.bounds.origin.y + self.scroll.y - self.top_pad();
        let drow = if rel_y < px(0.) { 0 } else { (rel_y / l.line_height) as usize };
        let row = self.display_map().to_row(drow);
        if row >= self.buffer.line_count() {
            return self.buffer.len();
        }
        let x = pos.x - l.text_x;
        self.buffer.line_start(row) + self.col_for_x(row, x.max(px(0.)))
    }

    pub(crate) fn top_pad(&self) -> Pixels {
        match self.mode {
            EditorMode::Full => px(4.),
            _ => px(0.),
        }
    }

    fn on_mouse_down(&mut self, ev: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        self.hover = None;
        self.diag_hover = None;
        if let Some(l) = &self.layout
            && let Some(sx) = l.scrollbar_x
                && ev.position.x >= sx {
                    let frac = ((ev.position.y - l.bounds.origin.y) / l.bounds.size.height).clamp(0., 1.);
                    let total = l.line_height * self.buffer.line_count() as f32;
                    self.scroll.y = (total * frac - l.bounds.size.height / 2.).max(px(0.));
                    self.autoscroll = false;
                    cx.notify();
                    return;
                }
        if let Some(l) = &self.layout
            && self.mode == EditorMode::Full
        {
            let fx = l.bounds.origin.x + l.gutter_w;
            if ev.position.x >= fx - px(13.) && ev.position.x < fx + px(4.) {
                let rel_y = ev.position.y - l.bounds.origin.y + self.scroll.y - self.top_pad();
                let row = self.display_map().to_row((rel_y / l.line_height).max(0.) as usize);
                if self.is_folded(row) || self.foldable_at(row).is_some() {
                    self.toggle_fold_row(row, cx);
                    return;
                }
            }
            if self.is_php() && ev.position.x >= l.bounds.origin.x && ev.position.x < fx - px(13.) {
                let rel_y = ev.position.y - l.bounds.origin.y + self.scroll.y - self.top_pad();
                let row = self.display_map().to_row((rel_y / l.line_height).max(0.) as usize);
                if row < self.buffer.line_count() {
                    cx.emit(EditorEvent::ToggleBreakpoint(row));
                    return;
                }
            }
        }
        let off = self.offset_for_position(ev.position);
        self.completion = None;
        if ev.modifiers.alt && ev.click_count == 1 && self.mode == EditorMode::Full {
            self.toggle_caret_at(off, cx);
            self.autoscroll = false;
            return;
        }
        if ev.modifiers.platform && (self.is_php() || self.lang == Some(lexer::Lang::Blade)) {
            self.move_to(off, false, cx);
            self.link = None;
            self.go_to_definition_at(off, cx);
            return;
        }
        match ev.click_count {
            2 => {
                let r = self.buffer.word_range_at(off);
                self.set_sel(Selection::new(r.start, r.end), cx);
            }
            3 => {
                let row = self.buffer.offset_to_point(off).row;
                let s = self.buffer.line_start(row);
                let e = if row + 1 < self.buffer.line_count() { self.buffer.line_start(row + 1) } else { self.buffer.len() };
                self.set_sel(Selection::new(s, e), cx);
            }
            _ => {
                self.selecting = true;
                self.move_to(off, ev.modifiers.shift, cx);
            }
        }
        self.autoscroll = false;
    }

    fn on_mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, _: &mut Context<Self>) {
        self.selecting = false;
    }

    fn on_mouse_move(&mut self, ev: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.selecting {
            let off = self.offset_for_position(ev.position);
            if off != self.sel.head {
                let a = self.sel.anchor;
                self.sel = Selection::new(a, off);
                self.autoscroll = true;
                cx.notify();
            }
            return;
        }
        let inside = self.layout.as_ref().map(|l| l.bounds.contains(&ev.position) && l.scrollbar_x.map(|x| ev.position.x < x).unwrap_or(true)).unwrap_or(false);
        self.update_diag_hover(if inside { Some(ev.position) } else { None }, cx);
        if !inside || !self.is_php() {
            if self.hover.is_some() || self.link.is_some() {
                self.hover = None;
                self.link = None;
                cx.notify();
            }
            return;
        }
        let off = self.offset_for_position(ev.position);
        let word = self.buffer.word_range_at(off);
        let over_word = !word.is_empty() && word.contains(&off);
        if ev.modifiers.platform {
            let new_link = crate::laravel_nav::arg_at(&self.text, off).map(|(_, r)| r).filter(|r| !r.is_empty()).or_else(|| over_word.then_some(word.clone()));
            if new_link != self.link {
                self.link = new_link;
                cx.notify();
            }
        } else if self.link.is_some() {
            self.link = None;
            cx.notify();
        }
        if !over_word {
            self.hover_anchor = None;
            self.hover_task = None;
            if self.hover.is_some() {
                self.hover = None;
                cx.notify();
            }
            return;
        }
        if self.hover_anchor == Some(word.start) {
            return;
        }
        self.hover_anchor = Some(word.start);
        if self.hover.as_ref().map(|h| !h.info.range.contains(&off)).unwrap_or(false) {
            self.hover = None;
            cx.notify();
        }
        let pos = ev.position;
        let _ = window;
        self.hover_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(450)).await;
            let _ = this.update(cx, |e, cx| {
                if e.hover_anchor != Some(word.start) || e.completion.is_some() {
                    return;
                }
                if let Some(Some(info)) = e.resolver_run(|r| r.hover(off)) {
                    e.hover = Some(HoverState { info, position: pos });
                    cx.notify();
                }
            });
        }));
    }

    fn diagnostics_at(&self, pos: Point<Pixels>) -> Vec<Diagnostic> {
        let Some(l) = &self.layout else { return Vec::new() };
        if self.diagnostics.is_empty() {
            return Vec::new();
        }
        let off = self.offset_for_position(pos);
        let row = self.buffer.offset_to_point(off).row;
        let in_gutter = pos.x < l.text_x + self.scroll.x - px(2.);
        let line_end = self.buffer.line_start(row) + self.buffer.line(row).trim_end_matches(['\n', '\r']).len();
        let past_end = off >= line_end && !in_gutter;
        self.diagnostics
            .iter()
            .filter(|d| {
                if in_gutter {
                    self.buffer.offset_to_point(d.range.start).row == row
                } else {
                    !past_end && d.range.start <= off && off < d.range.end.max(d.range.start + 1)
                }
            })
            .cloned()
            .collect()
    }

    fn update_diag_hover(&mut self, pos: Option<Point<Pixels>>, cx: &mut Context<Self>) {
        let hits = pos.map(|p| self.diagnostics_at(p)).unwrap_or_default();
        if hits.is_empty() {
            self.diag_key = None;
            self.diag_task = None;
            if self.diag_hover.take().is_some() {
                cx.notify();
            }
            return;
        }
        let key: Vec<Range<usize>> = hits.iter().map(|d| d.range.clone()).collect();
        if self.diag_key.as_ref() == Some(&key) {
            return;
        }
        self.diag_key = Some(key.clone());
        if self.diag_hover.take().is_some() {
            cx.notify();
        }
        let Some(pos) = pos else { return };
        self.diag_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(300)).await;
            let _ = this.update(cx, |e, cx| {
                if e.diag_key.as_ref() == Some(&key) && e.completion.is_none() {
                    e.diag_hover = Some((hits, pos));
                    cx.notify();
                }
            });
        }));
    }

    fn on_modifiers(&mut self, ev: &ModifiersChangedEvent, _: &mut Window, cx: &mut Context<Self>) {
        if !ev.modifiers.platform && self.link.is_some() {
            self.link = None;
            cx.notify();
        }
    }

    fn on_scroll(&mut self, ev: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.mode == EditorMode::SingleLine {
            return;
        }
        let lh = self.line_height;
        let d = match ev.delta {
            ScrollDelta::Pixels(p) => p,
            ScrollDelta::Lines(l) => point(px(l.x * 20.), lh * l.y * 3.),
        };
        let total = lh * self.display_map().total(self.buffer.line_count()) as f32;
        let view_h = self.layout.as_ref().map(|l| l.bounds.size.height).unwrap_or(px(400.));
        let max_y = (total - view_h * 0.5).max(px(0.));
        let (dx, dy) = if ev.modifiers.shift && d.x == px(0.) { (d.y, px(0.)) } else { (d.x, d.y) };
        self.scroll.y = (self.scroll.y - dy).clamp(px(0.), max_y);
        self.scroll.x = (self.scroll.x - dx).max(px(0.));
        self.autoscroll = false;
        self.hover = None;
        self.diag_hover = None;
        self.diag_key = None;
        cx.notify();
    }

    pub fn content_height(&self) -> Pixels {
        match self.mode {
            EditorMode::SingleLine => self.line_height,
            EditorMode::MultiLine { min_rows, max_rows } => {
                let rows = self.buffer.line_count().clamp(min_rows, max_rows);
                self.line_height * rows as f32
            }
            EditorMode::Full => px(0.),
        }
    }

    fn render_completion(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let c = self.completion.as_ref()?;
        if c.filtered.is_empty() {
            return None;
        }
        let goto = matches!(c.mode, CompletionMode::Goto | CompletionMode::Fix);
        let action = if c.mode == CompletionMode::Fix { "apply" } else { "open" };
        let pos = self.layout.as_ref()?.cursor?;
        let t = cx.theme().clone();
        let lh = self.line_height;
        let visible = 9usize;
        let start = c.selected.saturating_sub(visible - 1).min(c.filtered.len().saturating_sub(visible));
        let rows: Vec<gpui::AnyElement> = c
            .filtered
            .iter()
            .enumerate()
            .skip(start)
            .take(visible)
            .map(|(row, (i, hits))| {
                let item = &c.items[*i];
                let on = row == c.selected;
                let color = match item.kind {
                    CompletionKind::Method | CompletionKind::Function => t.fn_,
                    CompletionKind::Property | CompletionKind::Variable => t.va,
                    CompletionKind::Class => t.ty,
                    CompletionKind::Constant => t.nu,
                    CompletionKind::Keyword | CompletionKind::Folder | CompletionKind::File => t.kw,
                };
                let letter = match item.kind {
                    CompletionKind::Method => "m",
                    CompletionKind::Property => "p",
                    CompletionKind::Variable => "v",
                    CompletionKind::Class => "c",
                    CompletionKind::Function => "f",
                    CompletionKind::Constant => "k",
                    CompletionKind::Keyword | CompletionKind::Folder | CompletionKind::File => "",
                };
                let mut label = div().flex().flex_none();
                for (ci, ch) in item.label.chars().enumerate() {
                    let hit = hits.contains(&(ci as u32));
                    label = label.child(
                        div()
                            .when(hit, |d| d.text_color(if t.dark { t.ac2 } else { t.ac }).font_weight(FontWeight::SEMIBOLD))
                            .child(ch.to_string()),
                    );
                }
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .h(px(26.))
                    .px(px(10.))
                    .when(on, |d| d.bg(t.acw))
                    .child(match item.kind {
                        CompletionKind::Folder => div().size(px(16.)).flex_none().flex().items_center().justify_center().child(icon_sized("folder", 14., t.tx3)),
                        CompletionKind::File => div().size(px(16.)).flex_none().flex().items_center().justify_center().child(icon_sized("files", 14., t.file_color(&item.label, false))),
                        _ if letter.is_empty() => div().size(px(16.)).flex_none(),
                        _ => sym_badge(letter, color),
                    })
                    .child(label.font_family(MONO_FONT).text_size(px(12.5)))
                    .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_color(t.tx3).font_family(MONO_FONT).text_size(px(12.)).child(item.detail.clone()))
                    .child(div().flex_none().text_color(t.tx3).text_size(px(11.5)).child(item.source.rsplit('\\').next().unwrap_or("").to_string()))
                    .when(item.auto_import.is_some(), |d| d.child(div().flex_none().text_color(t.tx3).text_size(px(11.)).child("+use")))
                    .into_any_element()
            })
            .collect();
        let sel_item = c.filtered.get(c.selected).map(|(i, _)| &c.items[*i]);
        let doc = sel_item.and_then(|i| i.doc.clone().map(|d| (i.detail.clone(), d)));
        let pop = div()
            .w(px(460.))
            .bg(t.bg3)
            .rounded(px(8.))
            .shadow(t.shadow())
            .overflow_hidden()
            .text_size(px(13.))
            .text_color(t.tx)
            .font_family(UI_FONT)
            .py(px(4.))
            .children(rows)
            .when_some(doc, |d, (_, doc)| {
                d.child(
                    div()
                        .border_t_1()
                        .border_color(t.line)
                        .px(px(12.))
                        .py(px(8.))
                        .text_size(px(12.))
                        .text_color(t.tx2)
                        .max_h(px(120.))
                        .overflow_hidden()
                        .child(doc.lines().take(6).collect::<Vec<_>>().join("\n")),
                )
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .h(px(28.))
                    .px(px(10.))
                    .border_t_1()
                    .border_color(t.line)
                    .text_size(px(11.5))
                    .text_color(t.tx3)
                    .child(div().flex().gap(px(4.)).items_center().child(kbd("↵", cx)).child(if goto { action } else { "insert" }))
                    .when(!goto, |d| d.child(div().flex().gap(px(4.)).items_center().child(kbd("⇥", cx)).child("replace")))
                    .child(div().flex().gap(px(4.)).items_center().child(kbd("esc", cx)).child("close")),
            );
        Some(deferred(anchored().position(point(pos.x - px(36.), pos.y + lh + px(2.))).child(pop)).with_priority(1))
    }

    fn render_signature(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let sig = self.signature.as_ref()?;
        let pos = self.layout.as_ref()?.cursor?;
        let t = cx.theme().clone();
        let active = sig.params.get(sig.active).cloned();
        let hl = active.map(|r| (r, gpui::HighlightStyle { color: Some(t.ac), font_weight: Some(FontWeight::BOLD), ..Default::default() }));
        let text = gpui::StyledText::new(sig.label.clone()).with_highlights(hl);
        let pop = div()
            .max_w(px(640.))
            .px(px(10.))
            .py(px(5.))
            .bg(t.bg3)
            .rounded(px(6.))
            .border_1()
            .border_color(t.line2)
            .shadow(t.shadow())
            .font_family(MONO_FONT)
            .text_size(px(12.))
            .text_color(t.tx2)
            .child(text);
        Some(deferred(anchored().anchor(gpui::Anchor::BottomLeft).position(point(pos.x - px(12.), pos.y - px(4.))).child(pop)).with_priority(1))
    }

    fn render_hover(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        if self.hover.is_none() && self.diag_hover.is_none() {
            return None;
        }
        let t = cx.theme().clone();
        let diag_block = self.diag_hover.as_ref().map(|(ds, _)| {
            div().flex().flex_col().gap(px(6.)).px(px(12.)).py(px(9.)).children(ds.iter().map(|d| {
                let (ic, c) = match d.severity {
                    tusk_php::Severity::Error => ("err", t.err),
                    tusk_php::Severity::Warning => ("warn", t.warn),
                    tusk_php::Severity::Info => ("info", t.info),
                };
                let (msg, id) = match d.message.strip_suffix(']').and_then(|m| m.rsplit_once(" [")) {
                    Some((m, id)) => (m.to_string(), Some(id.to_string())),
                    None => (d.message.clone(), None),
                };
                div()
                    .flex()
                    .items_start()
                    .gap(px(8.))
                    .child(div().pt(px(2.)).child(icon_sized(ic, 14., c)))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .gap(px(3.))
                            .child(div().text_size(px(12.5)).text_color(t.tx).child(msg))
                            .child(
                                div()
                                    .flex()
                                    .gap(px(6.))
                                    .text_size(px(11.))
                                    .text_color(t.tx3)
                                    .child(d.source)
                                    .when_some(id, |el, id| el.child("·").child(div().font_family(MONO_FONT).child(id))),
                            ),
                    )
            }))
        });
        let has_diag = diag_block.is_some();
        let position = match (&self.diag_hover, &self.hover) {
            (Some((_, p)), _) => *p,
            (None, Some(h)) => h.position,
            _ => return None,
        };
        let type_block = self.hover.as_ref().map(|h| {
            let doc = h.info.doc.clone();
            div()
                .when(has_diag, |d| d.border_t_1().border_color(t.line))
                .child(
                    div()
                        .px(px(12.))
                        .py(px(8.))
                        .font_family(MONO_FONT)
                        .text_size(px(12.5))
                        .child(div().text_color(t.tx3).text_size(px(11.5)).font_family(UI_FONT).child(h.info.title.clone()))
                        .child(div().text_color(t.tx).child(h.info.detail.clone())),
                )
                .when_some(doc, |d, doc| d.child(div().border_t_1().border_color(t.line).px(px(12.)).py(px(8.)).text_size(px(12.5)).text_color(t.tx2).child(doc)))
        });
        let pop = div()
            .max_w(px(560.))
            .bg(t.bg3)
            .rounded(px(8.))
            .border_1()
            .border_color(t.line2)
            .shadow(t.shadow())
            .overflow_hidden()
            .text_color(t.tx)
            .font_family(UI_FONT)
            .children(diag_block)
            .children(type_block);
        Some(deferred(anchored().position(point(position.x, position.y + px(14.))).child(pop)).with_priority(1))
    }

}

pub(crate) fn map_col(map: &Option<Vec<usize>>, col: usize) -> usize {
    match map {
        Some(m) => m.get(col).copied().unwrap_or_else(|| *m.last().unwrap_or(&col)),
        None => col,
    }
}

pub(crate) fn unmap_col(map: &Option<Vec<usize>>, dcol: usize) -> usize {
    match map {
        Some(m) => match m.binary_search(&dcol) {
            Ok(i) => i,
            Err(i) => i.saturating_sub(1),
        },
        None => dcol,
    }
}

impl EntityInputHandler for Editor {
    fn text_for_range(&mut self, range_utf16: Range<usize>, actual: &mut Option<Range<usize>>, _: &mut Window, _: &mut Context<Self>) -> Option<String> {
        let r = self.range_from_utf16(&range_utf16);
        actual.replace(self.range_to_utf16(&r));
        Some(self.buffer.slice(r))
    }

    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> {
        Some(UTF16Selection { range: self.range_to_utf16(&self.sel.range()), reversed: self.sel.reversed() })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked.as_ref().map(|r| self.range_to_utf16(r))
    }

    fn unmark_text(&mut self, _: &mut Window, _: &mut Context<Self>) {
        self.marked = None;
    }

    fn replace_text_in_range(&mut self, range_utf16: Option<Range<usize>>, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let range = range_utf16.as_ref().map(|r| self.range_from_utf16(r)).or(self.marked.clone());
        self.marked = None;
        if range.is_none() && !self.extra.is_empty() && !self.in_multi {
            let t = text.to_string();
            self.multi(window, cx, move |e, _, cx| e.insert_typed(&t, None, cx));
            return;
        }
        self.insert_typed(text, range, cx);
    }

    fn replace_and_mark_text_in_range(&mut self, range_utf16: Option<Range<usize>>, text: &str, new_sel: Option<Range<usize>>, _: &mut Window, cx: &mut Context<Self>) {
        let range = range_utf16.as_ref().map(|r| self.range_from_utf16(r)).or(self.marked.clone()).unwrap_or(self.sel.range());
        let before = self.sel;
        let after = Selection::caret(range.start + text.len());
        self.buffer.edit(range.clone(), text, before, after, EditKind::Other);
        self.marked = if text.is_empty() { None } else { Some(range.start..range.start + text.len()) };
        let base16 = self.offset_to_utf16(range.start);
        self.sel = match new_sel {
            Some(s) => {
                let a = self.offset_from_utf16(base16 + s.start);
                let b = self.offset_from_utf16(base16 + s.end);
                Selection::new(a, b)
            }
            None => after,
        };
        self.after_edit(cx);
    }

    fn bounds_for_range(&mut self, range_utf16: Range<usize>, bounds: Bounds<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<Bounds<Pixels>> {
        let r = self.range_from_utf16(&range_utf16);
        let p = self.buffer.offset_to_point(r.start);
        let l = self.layout.as_ref()?;
        let x = self.line_x(p.row, p.column)?;
        let y = bounds.origin.y + l.line_height * self.display_map().to_display(p.row) as f32 - self.scroll.y + self.top_pad();
        Some(Bounds::new(point(l.text_x + x, y), gpui::size(px(2.), l.line_height)))
    }

    fn character_index_for_point(&mut self, pos: Point<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        let off = self.offset_for_position(pos);
        Some(self.offset_to_utf16(off))
    }
}

impl Editor {
    fn offset_to_utf16(&self, offset: usize) -> usize {
        let rope = self.buffer.rope();
        let c = rope.byte_to_char(self.buffer.clip(offset));
        rope.char_to_utf16_cu(c)
    }

    fn offset_from_utf16(&self, u: usize) -> usize {
        let rope = self.buffer.rope();
        let u = u.min(rope.len_utf16_cu());
        let c = rope.utf16_cu_to_char(u);
        rope.char_to_byte(c)
    }

    fn range_to_utf16(&self, r: &Range<usize>) -> Range<usize> {
        self.offset_to_utf16(r.start)..self.offset_to_utf16(r.end)
    }

    fn range_from_utf16(&self, r: &Range<usize>) -> Range<usize> {
        self.offset_from_utf16(r.start)..self.offset_from_utf16(r.end)
    }
}

impl Render for Editor {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.theme().clone();
        let entity: Entity<Editor> = cx.entity();
        let completion = self.render_completion(cx);
        let hover = self.render_hover(cx);
        let signature = self.render_signature(cx);
        let full = self.mode == EditorMode::Full;
        let find = if full { self.render_find(cx) } else { None };
        if full && let Some(s) = cx.try_global::<crate::settings::Settings>() {
            self.font_size = px(s.font_size);
            self.line_height = px(s.line_px());
            if self.font_family.as_ref() != s.editor_font {
                self.font_family = s.editor_font.clone().into();
            }
            self.tab_size = s.tab_size.max(1);
            self.use_tabs = s.use_tabs;
        }
        div()
            .id("editor")
            .key_context("Editor")
            .track_focus(&self.focus)
            .cursor(CursorStyle::IBeam)
            .on_action(cx.listener(Self::move_left))
            .on_action(cx.listener(Self::move_right))
            .on_action(cx.listener(Self::move_up))
            .on_action(cx.listener(Self::move_down))
            .on_action(cx.listener(Self::select_left))
            .on_action(cx.listener(Self::select_right))
            .on_action(cx.listener(Self::select_up))
            .on_action(cx.listener(Self::select_down))
            .on_action(cx.listener(Self::move_word_left))
            .on_action(cx.listener(Self::move_word_right))
            .on_action(cx.listener(Self::select_word_left))
            .on_action(cx.listener(Self::select_word_right))
            .on_action(cx.listener(Self::move_line_start))
            .on_action(cx.listener(Self::move_line_end))
            .on_action(cx.listener(Self::select_line_start))
            .on_action(cx.listener(Self::select_line_end))
            .on_action(cx.listener(Self::move_doc_start))
            .on_action(cx.listener(Self::move_doc_end))
            .on_action(cx.listener(Self::select_doc_start))
            .on_action(cx.listener(Self::select_doc_end))
            .on_action(cx.listener(Self::page_up))
            .on_action(cx.listener(Self::page_down))
            .on_action(cx.listener(Self::backspace))
            .on_action(cx.listener(Self::delete))
            .on_action(cx.listener(Self::delete_word_left))
            .on_action(cx.listener(Self::delete_word_right))
            .on_action(cx.listener(Self::newline))
            .on_action(cx.listener(Self::newline_below))
            .on_action(cx.listener(Self::tab))
            .on_action(cx.listener(Self::outdent))
            .on_action(cx.listener(Self::undo))
            .on_action(cx.listener(Self::redo))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::cut))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::select_word))
            .on_action(cx.listener(Self::duplicate_line))
            .on_action(cx.listener(Self::delete_line))
            .on_action(cx.listener(Self::toggle_comment))
            .on_action(cx.listener(Self::move_line_up))
            .on_action(cx.listener(Self::move_line_down))
            .on_action(cx.listener(Self::go_to_definition))
            .on_action(cx.listener(Self::go_to_implementation))
            .on_action(cx.listener(Self::optimize_imports))
            .on_action(cx.listener(Self::show_fixes))
            .on_action(cx.listener(Self::show_completions))
            .on_action(cx.listener(Self::escape))
            .on_action(cx.listener(Self::save_action))
            .when(full, |d| {
                d.on_action(cx.listener(Self::act_fold))
                    .on_action(cx.listener(Self::act_unfold))
                    .on_action(cx.listener(Self::act_fold_all))
                    .on_action(cx.listener(Self::act_unfold_all))
                    .on_action(cx.listener(Self::act_add_caret_above))
                    .on_action(cx.listener(Self::act_add_caret_below))
                    .on_action(cx.listener(Self::act_select_next))
                    .on_action(cx.listener(Self::act_unselect))
                    .on_action(cx.listener(Self::act_select_all_occ))
                    .on_action(cx.listener(Self::find_on_action_find))
                    .on_action(cx.listener(Self::find_on_action_replace))
                    .on_action(cx.listener(Self::find_on_action_next))
                    .on_action(cx.listener(Self::find_on_action_prev))
                    .on_action(cx.listener(Self::find_on_action_close))
                    .on_action(cx.listener(Self::find_on_action_replace_next))
                    .on_action(cx.listener(Self::find_on_action_replace_all))
            })
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_scroll(cx.listener(Self::on_scroll))
            .on_modifiers_changed(cx.listener(Self::on_modifiers))
            .when(full, |d| d.size_full().bg(t.bg))
            .when(!full, |d| d.w_full().h(self.content_height()))
            .overflow_hidden()
            .relative()
            .child(EditorElement::new(entity))
            .children(completion)
            .children(hover)
            .children(signature)
            .children(find)
    }
}
