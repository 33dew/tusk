use std::borrow::Cow;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use alacritty_terminal::event::{Event as TermEvent, EventListener, WindowSize};
use alacritty_terminal::event_loop::{EventLoop, EventLoopSender, Msg};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line, Point as GridPoint, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::{Config, Term, TermMode};
use alacritty_terminal::tty::{self, Shell};
use alacritty_terminal::vte::ansi::{Color as AnsiColor, CursorShape, NamedColor, Rgb};
use futures::StreamExt;
use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use gpui::{
    App, Bounds, ClipboardItem, ContentMask, Context, Element, ElementId, Entity, EventEmitter, FocusHandle, Focusable, FontStyle,
    FontWeight, GlobalElementId, Hsla, InspectorElementId, InteractiveElement, IntoElement, KeyDownEvent, Keystroke, LayoutId,
    MouseButton, MouseDownEvent, MouseMoveEvent, PaintQuad, ParentElement, Pixels, Point, Render, ScrollDelta, ScrollEvent, ShapedLine,
    Style, Styled, Task, TextAlign, TextRun, UnderlineStyle, Window, div, fill, font, point, px, relative, rgb, size,
};

use crate::theme::{ActiveTheme, MONO_FONT, Theme};

const PAD: f32 = 10.;

#[derive(Clone)]
struct Listener(UnboundedSender<TermEvent>);

impl EventListener for Listener {
    fn send_event(&self, event: TermEvent) {
        let _ = self.0.unbounded_send(event);
    }
}

#[derive(Clone, Copy)]
struct Dims {
    cols: usize,
    rows: usize,
}

impl Dimensions for Dims {
    fn total_lines(&self) -> usize {
        self.rows
    }
    fn screen_lines(&self) -> usize {
        self.rows
    }
    fn columns(&self) -> usize {
        self.cols
    }
}

pub enum TerminalEvent {
    TitleChanged,
    Exited,
}

#[derive(Clone, Copy)]
struct Geometry {
    origin: Point<Pixels>,
    cell_w: Pixels,
    line_h: Pixels,
}

pub struct Terminal {
    pub focus: FocusHandle,
    term: Arc<FairMutex<Term<Listener>>>,
    sender: EventLoopSender,
    pub title: String,
    pub command: Option<String>,
    pub exited: Option<i32>,
    dims: Dims,
    geometry: Option<Geometry>,
    scroll_acc: f32,
    selecting: bool,
    _events: Task<()>,
}

impl EventEmitter<TerminalEvent> for Terminal {}

impl Focusable for Terminal {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        let _ = self.sender.send(Msg::Shutdown);
    }
}

pub struct Spawned {
    term: Arc<FairMutex<Term<Listener>>>,
    sender: EventLoopSender,
    rx: UnboundedReceiver<TermEvent>,
    title: String,
    command: Option<String>,
    dims: Dims,
}

impl Terminal {
    pub fn spawn(cwd: PathBuf, command: Option<String>) -> anyhow::Result<Spawned> {
        let (tx, rx) = unbounded::<TermEvent>();
        let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".into());
        let args = match &command {
            Some(c) => vec!["-l".into(), "-c".into(), c.clone()],
            None => vec!["-l".into()],
        };
        let mut env = HashMap::new();
        env.insert("TERM".into(), "xterm-256color".into());
        env.insert("COLORTERM".into(), "truecolor".into());
        env.insert("TERM_PROGRAM".into(), "tusk".into());
        env.insert("LANG".into(), std::env::var("LANG").unwrap_or_else(|_| "en_US.UTF-8".into()));
        let opts = tty::Options { shell: Some(Shell::new(shell.clone(), args)), working_directory: Some(cwd), drain_on_exit: true, env };
        let dims = Dims { cols: 100, rows: 12 };
        let pty = tty::new(&opts, WindowSize { num_lines: dims.rows as u16, num_cols: dims.cols as u16, cell_width: 8, cell_height: 18 }, 0)?;
        let term = Arc::new(FairMutex::new(Term::new(Config::default(), &dims, Listener(tx.clone()))));
        let event_loop = EventLoop::new(term.clone(), Listener(tx), pty, true, false)?;
        let sender = event_loop.channel();
        event_loop.spawn();
        let title = command.clone().unwrap_or_else(|| shell.rsplit('/').next().unwrap_or("shell").to_string());
        Ok(Spawned { term, sender, rx, title, command, dims })
    }

    pub fn new(s: Spawned, cx: &mut Context<Self>) -> Self {
        let Spawned { term, sender, mut rx, title, command, dims } = s;
        let events = cx.spawn(async move |this, cx| {
            while let Some(ev) = rx.next().await {
                let mut batch = vec![ev];
                while let Ok(ev) = rx.try_recv() {
                    batch.push(ev);
                }
                if this.update(cx, |t, cx| t.handle_events(batch, cx)).is_err() {
                    break;
                }
                cx.background_executor().timer(Duration::from_millis(6)).await;
            }
        });
        Self {
            focus: cx.focus_handle(),
            term,
            sender,
            title,
            command,
            exited: None,
            dims,
            geometry: None,
            scroll_acc: 0.,
            selecting: false,
            _events: events,
        }
    }

    fn handle_events(&mut self, events: Vec<TermEvent>, cx: &mut Context<Self>) {
        for ev in events {
            match ev {
                TermEvent::Title(t) if self.command.is_none() => {
                    let t = t.trim().to_string();
                    if !t.is_empty() && t != self.title {
                        self.title = t;
                        cx.emit(TerminalEvent::TitleChanged);
                    }
                }
                TermEvent::PtyWrite(s) => self.write(s.into_bytes()),
                TermEvent::ClipboardStore(_, s) => cx.write_to_clipboard(ClipboardItem::new_string(s)),
                TermEvent::ClipboardLoad(_, f) => {
                    let text = cx.read_from_clipboard().and_then(|c| c.text()).unwrap_or_default();
                    self.write(f(&text).into_bytes());
                }
                TermEvent::ColorRequest(i, f) => {
                    let c = ansi_rgb(i, cx.theme());
                    self.write(f(c).into_bytes());
                }
                TermEvent::TextAreaSizeRequest(f) => {
                    let ws = self.window_size();
                    self.write(f(ws).into_bytes());
                }
                TermEvent::ChildExit(status) => {
                    self.exited = Some(status.code().unwrap_or(-1));
                    cx.emit(TerminalEvent::Exited);
                }
                TermEvent::Exit => {
                    if self.exited.is_none() {
                        self.exited = Some(0);
                        cx.emit(TerminalEvent::Exited);
                    }
                }
                _ => {}
            }
        }
        cx.notify();
    }

    fn window_size(&self) -> WindowSize {
        let (cw, lh) = self.geometry.map(|g| (f32::from(g.cell_w), f32::from(g.line_h))).unwrap_or((8., 18.));
        WindowSize { num_lines: self.dims.rows as u16, num_cols: self.dims.cols as u16, cell_width: cw as u16, cell_height: lh as u16 }
    }

    pub fn write(&self, bytes: Vec<u8>) {
        if bytes.is_empty() || self.exited.is_some() {
            return;
        }
        let _ = self.sender.send(Msg::Input(Cow::Owned(bytes)));
    }

    fn resize(&mut self, cols: usize, rows: usize) {
        let cols = cols.max(2);
        let rows = rows.max(1);
        if cols == self.dims.cols && rows == self.dims.rows {
            return;
        }
        self.dims = Dims { cols, rows };
        self.term.lock().resize(self.dims);
        let _ = self.sender.send(Msg::Resize(self.window_size()));
    }

    fn paste(&self, cx: &mut Context<Self>) {
        let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) else { return };
        let text = text.replace("\r\n", "\r").replace('\n', "\r");
        let bracketed = self.term.lock().mode().contains(TermMode::BRACKETED_PASTE);
        self.term.lock().scroll_display(Scroll::Bottom);
        if bracketed {
            self.write(format!("\x1b[200~{}\x1b[201~", text.replace('\x1b', "")).into_bytes());
        } else {
            self.write(text.into_bytes());
        }
    }

    fn copy(&self, cx: &mut Context<Self>) -> bool {
        let text = self.term.lock().selection_to_string();
        match text.filter(|t| !t.is_empty()) {
            Some(t) => {
                cx.write_to_clipboard(ClipboardItem::new_string(t));
                true
            }
            None => false,
        }
    }

    fn key_down(&mut self, ev: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let ks = &ev.keystroke;
        if ks.modifiers.platform {
            match ks.key.as_str() {
                "c" => {
                    if self.copy(cx) {
                        cx.stop_propagation();
                    }
                }
                "v" => {
                    self.paste(cx);
                    cx.stop_propagation();
                }
                "backspace" => {
                    self.write(b"\x15".to_vec());
                    cx.stop_propagation();
                }
                "left" => {
                    self.write(b"\x01".to_vec());
                    cx.stop_propagation();
                }
                "right" => {
                    self.write(b"\x05".to_vec());
                    cx.stop_propagation();
                }
                _ => {}
            }
            return;
        }
        let mode = *self.term.lock().mode();
        if let Some(bytes) = key_bytes(ks, mode) {
            {
                let mut term = self.term.lock();
                term.selection = None;
                term.scroll_display(Scroll::Bottom);
            }
            self.write(bytes);
            cx.stop_propagation();
            cx.notify();
        }
    }

    fn grid_point(&self, pos: Point<Pixels>) -> Option<(GridPoint, Side)> {
        let g = self.geometry?;
        let x = f32::from(pos.x - g.origin.x).max(0.);
        let y = f32::from(pos.y - g.origin.y).max(0.);
        let cw = f32::from(g.cell_w);
        let col = ((x / cw) as usize).min(self.dims.cols.saturating_sub(1));
        let side = if x - col as f32 * cw > cw / 2. { Side::Right } else { Side::Left };
        let row = ((y / f32::from(g.line_h)) as usize).min(self.dims.rows.saturating_sub(1));
        let offset = self.term.lock().grid().display_offset() as i32;
        Some((GridPoint::new(Line(row as i32 - offset), Column(col)), side))
    }

    fn mouse_down(&mut self, ev: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        let Some((p, side)) = self.grid_point(ev.position) else { return };
        let ty = match ev.click_count {
            2 => SelectionType::Semantic,
            3 => SelectionType::Lines,
            _ => SelectionType::Simple,
        };
        self.term.lock().selection = Some(Selection::new(ty, p, side));
        self.selecting = true;
        cx.notify();
    }

    fn mouse_move(&mut self, ev: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if !self.selecting || ev.pressed_button != Some(MouseButton::Left) {
            return;
        }
        let Some((p, side)) = self.grid_point(ev.position) else { return };
        if let Some(sel) = self.term.lock().selection.as_mut() {
            sel.update(p, side);
        }
        cx.notify();
    }

    fn mouse_up(&mut self, _: &gpui::MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.selecting = false;
        let mut term = self.term.lock();
        if term.selection.as_ref().is_some_and(|s| s.is_empty()) {
            term.selection = None;
        }
        cx.notify();
    }

    fn scroll(&mut self, ev: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        let lh = self.geometry.map(|g| f32::from(g.line_h)).unwrap_or(18.);
        let dy = match ev.delta {
            ScrollDelta::Pixels(p) => f32::from(p.y),
            ScrollDelta::Lines(l) => l.y * lh * 3.,
        };
        self.scroll_acc += dy;
        let lines = (self.scroll_acc / lh) as i32;
        if lines == 0 {
            return;
        }
        self.scroll_acc -= lines as f32 * lh;
        let mode = *self.term.lock().mode();
        if mode.contains(TermMode::ALT_SCREEN) && mode.contains(TermMode::ALTERNATE_SCROLL) {
            let seq: &[u8] = match (lines > 0, mode.contains(TermMode::APP_CURSOR)) {
                (true, true) => b"\x1bOA",
                (true, false) => b"\x1b[A",
                (false, true) => b"\x1bOB",
                (false, false) => b"\x1b[B",
            };
            self.write(seq.repeat(lines.unsigned_abs() as usize));
        } else {
            self.term.lock().scroll_display(Scroll::Delta(lines));
        }
        cx.notify();
    }
}

impl Render for Terminal {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.theme();
        div()
            .id("terminal")
            .key_context("Terminal")
            .track_focus(&self.focus)
            .size_full()
            .bg(t.bg)
            .cursor(gpui::CursorStyle::IBeam)
            .on_key_down(cx.listener(Self::key_down))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
            .on_mouse_move(cx.listener(Self::mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::mouse_up))
            .on_scroll(cx.listener(Self::scroll))
            .child(TerminalElement { terminal: cx.entity() })
    }
}

fn key_bytes(ks: &Keystroke, mode: TermMode) -> Option<Vec<u8>> {
    let m = &ks.modifiers;
    let app = mode.contains(TermMode::APP_CURSOR);
    let modcode = 1 + m.shift as u8 + 2 * m.alt as u8 + 4 * m.control as u8;
    let csi = |c: char| -> Vec<u8> {
        if modcode > 1 {
            format!("\x1b[1;{modcode}{c}").into_bytes()
        } else if app {
            format!("\x1bO{c}").into_bytes()
        } else {
            format!("\x1b[{c}").into_bytes()
        }
    };
    let tilde = |n: u8| -> Vec<u8> {
        if modcode > 1 { format!("\x1b[{n};{modcode}~").into_bytes() } else { format!("\x1b[{n}~").into_bytes() }
    };
    let out = match ks.key.as_str() {
        "enter" => b"\r".to_vec(),
        "backspace" if m.alt => b"\x1b\x7f".to_vec(),
        "backspace" if m.control => b"\x08".to_vec(),
        "backspace" => b"\x7f".to_vec(),
        "tab" if m.shift => b"\x1b[Z".to_vec(),
        "tab" => b"\t".to_vec(),
        "escape" => b"\x1b".to_vec(),
        "left" if m.alt && !m.shift && !m.control => b"\x1bb".to_vec(),
        "right" if m.alt && !m.shift && !m.control => b"\x1bf".to_vec(),
        "up" => csi('A'),
        "down" => csi('B'),
        "right" => csi('C'),
        "left" => csi('D'),
        "home" => csi('H'),
        "end" => csi('F'),
        "pageup" => tilde(5),
        "pagedown" => tilde(6),
        "delete" => tilde(3),
        "insert" => tilde(2),
        "f1" => b"\x1bOP".to_vec(),
        "f2" => b"\x1bOQ".to_vec(),
        "f3" => b"\x1bOR".to_vec(),
        "f4" => b"\x1bOS".to_vec(),
        "f5" => tilde(15),
        "f6" => tilde(17),
        "f7" => tilde(18),
        "f8" => tilde(19),
        "f9" => tilde(20),
        "f10" => tilde(21),
        "f11" => tilde(23),
        "f12" => tilde(24),
        "space" if m.control => vec![0],
        k if m.control && k.chars().count() == 1 => {
            let c = k.chars().next()?.to_ascii_lowercase();
            let b = match c {
                'a'..='z' => c as u8 - b'a' + 1,
                '[' => 0x1b,
                '\\' => 0x1c,
                ']' => 0x1d,
                '^' | '6' => 0x1e,
                '_' | '-' => 0x1f,
                '@' | '2' => 0,
                _ => return None,
            };
            if m.alt { vec![0x1b, b] } else { vec![b] }
        }
        _ => {
            let text = ks.key_char.clone().or_else(|| (ks.key == "space").then(|| " ".to_string()))?;
            text.into_bytes()
        }
    };
    Some(out)
}

fn hex(c: u32) -> Rgb {
    Rgb { r: (c >> 16) as u8, g: (c >> 8) as u8, b: c as u8 }
}

fn palette(t: &Theme) -> [u32; 16] {
    if t.dark {
        [
            0x1C1F26, 0xF0727C, 0x6FD39B, 0xE8C26B, 0x7AA7FF, 0xB79CFF, 0x5FD0C8, 0xC9CED8, 0x5C6370, 0xFF8C95, 0x8BE3B0, 0xF5D58A, 0x9BBEFF,
            0xCDB8FF, 0x84E1DA, 0xF2F4F8,
        ]
    } else {
        [
            0x2A2D35, 0xC9383F, 0x23864E, 0x9A6B00, 0x2F5FCC, 0x7451D9, 0x0E7F7A, 0x8A8F9A, 0x5C6370, 0xD9454C, 0x2E9A5C, 0xB07D00, 0x3D6FE0,
            0x8463EB, 0x15928C, 0x2A2D35,
        ]
    }
}

fn ansi_rgb(i: usize, t: &Theme) -> Rgb {
    let p = palette(t);
    match i {
        0..=15 => hex(p[i]),
        16..=231 => {
            let i = i - 16;
            let lv = |v: usize| if v == 0 { 0 } else { (55 + v * 40) as u8 };
            Rgb { r: lv(i / 36), g: lv((i / 6) % 6), b: lv(i % 6) }
        }
        232..=255 => {
            let v = (8 + (i - 232) * 10) as u8;
            Rgb { r: v, g: v, b: v }
        }
        _ => {
            let h = t.tx.to_rgb();
            Rgb { r: (h.r * 255.) as u8, g: (h.g * 255.) as u8, b: (h.b * 255.) as u8 }
        }
    }
}

fn to_hsla(r: Rgb) -> Hsla {
    rgb(((r.r as u32) << 16) | ((r.g as u32) << 8) | r.b as u32).into()
}

fn resolve(c: AnsiColor, t: &Theme, fg: bool) -> Hsla {
    match c {
        AnsiColor::Spec(r) => to_hsla(r),
        AnsiColor::Indexed(i) => to_hsla(ansi_rgb(i as usize, t)),
        AnsiColor::Named(n) => match n {
            NamedColor::Foreground | NamedColor::BrightForeground => t.tx,
            NamedColor::DimForeground => t.tx2,
            NamedColor::Background => {
                if fg {
                    t.bg
                } else {
                    gpui::transparent_black()
                }
            }
            NamedColor::Cursor => t.ac,
            n => {
                let i = n as usize;
                if i < 16 {
                    to_hsla(ansi_rgb(i, t))
                } else if (NamedColor::DimBlack as usize..=NamedColor::DimWhite as usize).contains(&i) {
                    to_hsla(ansi_rgb(i - NamedColor::DimBlack as usize, t)).opacity(0.7)
                } else {
                    t.tx
                }
            }
        },
    }
}

struct TerminalElement {
    terminal: Entity<Terminal>,
}

pub struct TermPrepaint {
    rects: Vec<PaintQuad>,
    lines: Vec<(Point<Pixels>, ShapedLine)>,
    cursor: Option<PaintQuad>,
    line_h: Pixels,
}

#[derive(Clone, Copy, PartialEq)]
struct CellStyle {
    fg: Hsla,
    bold: bool,
    italic: bool,
    underline: bool,
    strike: bool,
}

impl Element for TerminalElement {
    type RequestLayoutState = ();
    type PrepaintState = TermPrepaint;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, window: &mut Window, cx: &mut App) -> (LayoutId, ()) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = relative(1.).into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> TermPrepaint {
        let t = cx.theme().clone();
        let fs = px(12.5);
        let lh = px(18.);
        let mut base = font(MONO_FONT);
        base.features = gpui::FontFeatures::disable_ligatures();
        let ts = window.text_system().clone();
        let cw = ts.shape_line("m".into(), fs, &[run(1, &base, t.tx, false, false, false, false)], None).width;
        let origin = point(bounds.origin.x + px(PAD), bounds.origin.y + px(PAD) * 0.6);
        let cols = (f32::from(bounds.size.width - px(PAD * 2.)) / f32::from(cw)).floor().max(2.) as usize;
        let rows = (f32::from(bounds.size.height - px(PAD) * 1.2) / f32::from(lh)).floor().max(1.) as usize;
        let focused = self.terminal.read(cx).focus.is_focused(window);
        let term_arc = self.terminal.update(cx, |term, _| {
            term.resize(cols, rows);
            term.geometry = Some(Geometry { origin, cell_w: cw, line_h: lh });
            term.term.clone()
        });
        let term = term_arc.lock();
        let content = term.renderable_content();
        let offset = content.display_offset as i32;
        let sel = content.selection;
        let mut rows_text: Vec<(String, Vec<(usize, CellStyle)>)> = vec![(String::new(), Vec::new()); rows];
        let mut rects: Vec<PaintQuad> = Vec::new();
        let mut bg_run: Option<(usize, usize, usize, Hsla)> = None;
        let flush_bg = |r: &mut Option<(usize, usize, usize, Hsla)>, rects: &mut Vec<PaintQuad>| {
            if let Some((row, c0, c1, color)) = r.take() {
                rects.push(fill(
                    Bounds::new(point(origin.x + cw * c0 as f32, origin.y + lh * row as f32), size(cw * (c1 - c0) as f32, lh)),
                    color,
                ));
            }
        };
        for cell in content.display_iter {
            let row = cell.point.line.0 + offset;
            if row < 0 || row as usize >= rows {
                continue;
            }
            let row = row as usize;
            let col = cell.point.column.0;
            if cell.flags.contains(Flags::WIDE_CHAR_SPACER) || cell.flags.contains(Flags::LEADING_WIDE_CHAR_SPACER) {
                continue;
            }
            let mut fg = resolve(cell.fg, &t, true);
            let mut bg = resolve(cell.bg, &t, false);
            if cell.flags.contains(Flags::INVERSE) {
                let bgc = if bg.a == 0. { t.bg } else { bg };
                bg = fg;
                fg = bgc;
            }
            if cell.flags.contains(Flags::DIM) {
                fg = fg.opacity(0.65);
            }
            let selected = sel.is_some_and(|s| s.contains(cell.point));
            if selected {
                bg = t.sel;
            }
            let width = if cell.flags.contains(Flags::WIDE_CHAR) { 2 } else { 1 };
            if bg.a > 0. {
                match &mut bg_run {
                    Some((r, _, c1, color)) if *r == row && *c1 == col && *color == bg => *c1 = col + width,
                    _ => {
                        flush_bg(&mut bg_run, &mut rects);
                        bg_run = Some((row, col, col + width, bg));
                    }
                }
            } else {
                flush_bg(&mut bg_run, &mut rects);
            }
            let (text, runs) = &mut rows_text[row];
            let cur_cols = text.chars().count();
            if cur_cols < col {
                let pad = col - cur_cols;
                text.push_str(&" ".repeat(pad));
                push_run(runs, pad, CellStyle { fg: t.tx, bold: false, italic: false, underline: false, strike: false });
            }
            let ch = if cell.flags.contains(Flags::HIDDEN) || cell.c == '\t' { ' ' } else { cell.c };
            let before = text.len();
            text.push(ch);
            if let Some(zw) = cell.zerowidth() {
                for z in zw {
                    text.push(*z);
                }
            }
            let style = CellStyle {
                fg,
                bold: cell.flags.contains(Flags::BOLD),
                italic: cell.flags.contains(Flags::ITALIC),
                underline: cell.flags.intersects(Flags::ALL_UNDERLINES),
                strike: cell.flags.contains(Flags::STRIKEOUT),
            };
            push_run(runs, text.len() - before, style);
        }
        flush_bg(&mut bg_run, &mut rects);
        let mut lines = Vec::new();
        for (row, (text, runs)) in rows_text.into_iter().enumerate() {
            let trimmed_len = text.trim_end().len();
            if trimmed_len == 0 {
                continue;
            }
            let mut text_runs = Vec::new();
            let mut used = 0;
            for (len, st) in runs {
                if used >= trimmed_len {
                    break;
                }
                let len = len.min(trimmed_len - used);
                text_runs.push(run(len, &base, st.fg, st.bold, st.italic, st.underline, st.strike));
                used += len;
            }
            let shaped = ts.shape_line(text[..trimmed_len].to_string().into(), fs, &text_runs, None);
            lines.push((point(origin.x, origin.y + lh * row as f32), shaped));
        }
        let cursor = (content.mode.contains(TermMode::SHOW_CURSOR) && self.terminal.read(cx).exited.is_none())
            .then(|| {
                let row = content.cursor.point.line.0 + offset;
                if row < 0 || row as usize >= rows {
                    return None;
                }
                let p = point(origin.x + cw * content.cursor.point.column.0 as f32, origin.y + lh * row as f32);
                Some(match (focused, content.cursor.shape) {
                    (false, _) => gpui::outline(Bounds::new(p, size(cw, lh)), t.ac, gpui::BorderStyle::Solid),
                    (true, CursorShape::Beam) => fill(Bounds::new(p, size(px(2.), lh)), t.ac),
                    (true, CursorShape::Underline) => fill(Bounds::new(point(p.x, p.y + lh - px(2.)), size(cw, px(2.))), t.ac),
                    (true, _) => fill(Bounds::new(p, size(cw, lh)), t.ac.opacity(0.75)),
                })
            })
            .flatten();
        TermPrepaint { rects, lines, cursor, line_h: lh }
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        p: &mut TermPrepaint,
        window: &mut Window,
        cx: &mut App,
    ) {
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            for q in p.rects.drain(..) {
                window.paint_quad(q);
            }
            if let Some(c) = p.cursor.take() {
                window.paint_quad(c);
            }
            for (o, l) in &p.lines {
                let _ = l.paint(*o, p.line_h, TextAlign::Left, None, window, cx);
            }
        });
    }
}

fn push_run(runs: &mut Vec<(usize, CellStyle)>, len: usize, style: CellStyle) {
    match runs.last_mut() {
        Some((l, s)) if *s == style => *l += len,
        _ => runs.push((len, style)),
    }
}

fn run(len: usize, base: &gpui::Font, color: Hsla, bold: bool, italic: bool, underline: bool, strike: bool) -> TextRun {
    let mut f = base.clone();
    if bold {
        f.weight = FontWeight::BOLD;
    }
    if italic {
        f.style = FontStyle::Italic;
    }
    TextRun {
        len,
        font: f,
        color,
        background_color: None,
        underline: underline.then(|| UnderlineStyle { thickness: px(1.), color: Some(color), wavy: false }),
        strikethrough: strike.then(|| gpui::StrikethroughStyle { thickness: px(1.), color: Some(color) }),
    }
}
