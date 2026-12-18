use std::ffi::OsString;
use std::io::{Read, Write};
use std::num::NonZeroU16;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

use anyhow::Result;
use portable_pty::{CommandBuilder, MasterPty, PtySize, native_pty_system};
use ratatui::buffer::Buffer;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};

use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::Msg;
use crate::shell::Shell;

#[derive(Default)]
pub struct Replies(Vec<u8>);

impl vt100::Callbacks for Replies {
    fn unhandled_csi(
        &mut self,
        screen: &mut vt100::Screen,
        i1: Option<u8>,
        _i2: Option<u8>,
        params: &[&[u16]],
        c: char,
    ) {
        let p = params.first().and_then(|p| p.first()).copied().unwrap_or(0);
        match (i1, c) {
            (None, 'c') if p == 0 => self.0.extend_from_slice(b"\x1b[?62;22c"),
            (Some(b'>'), 'c') => self.0.extend_from_slice(b"\x1b[>0;10;1c"),
            (None, 'n') if p == 5 => self.0.extend_from_slice(b"\x1b[0n"),
            (None, 'n') if p == 6 => {
                let (r, c) = screen.cursor_position();
                self.0
                    .extend_from_slice(format!("\x1b[{};{}R", r + 1, c + 1).as_bytes());
            }
            _ => {}
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Selection {
    anchor: (u16, u16),
    head: (u16, u16),
    held: bool,
    moved: bool,
}

impl Selection {
    fn at(pos: (u16, u16)) -> Self {
        Self {
            anchor: pos,
            head: pos,
            held: true,
            moved: false,
        }
    }

    pub fn range(&self) -> ((u16, u16), (u16, u16)) {
        if self.head < self.anchor {
            (self.head, self.anchor)
        } else {
            (self.anchor, self.head)
        }
    }

    pub fn contains(&self, row: u16, col: u16) -> bool {
        let (start, end) = self.range();
        (row, col) >= start && (row, col) <= end
    }

    pub fn text(&self, screen: &vt100::Screen) -> String {
        let ((r0, c0), (r1, c1)) = self.range();
        let raw = screen.contents_between(r0, c0, r1, c1.saturating_add(1));
        raw.split('\n')
            .map(str::trim_end)
            .collect::<Vec<_>>()
            .join("\n")
    }
}

fn word_at(screen: &vt100::Screen, row: u16, col: u16) -> Option<(u16, u16)> {
    let solid = |c: u16| {
        screen.cell(row, c).is_some_and(|cell| {
            let t = cell.contents();
            !t.is_empty() && !t.chars().all(char::is_whitespace)
        })
    };
    if !solid(col) {
        return None;
    }
    let mut start = col;
    while start > 0 && solid(start - 1) {
        start -= 1;
    }
    let mut end = col;
    while solid(end + 1) {
        end += 1;
    }
    Some((start, end))
}

const SCROLLBACK: usize = 5000;
const MAX_PENDING: usize = 1 << 16;

#[derive(Clone, Copy, PartialEq)]
struct Pen {
    fg: vt100::Color,
    bg: vt100::Color,
    bold: bool,
    dim: bool,
    italic: bool,
    underline: bool,
    inverse: bool,
}

impl Pen {
    const PLAIN: Pen = Pen {
        fg: vt100::Color::Default,
        bg: vt100::Color::Default,
        bold: false,
        dim: false,
        italic: false,
        underline: false,
        inverse: false,
    };

    fn of(cell: &vt100::Cell) -> Self {
        Self {
            fg: cell.fgcolor(),
            bg: cell.bgcolor(),
            bold: cell.bold(),
            dim: cell.dim(),
            italic: cell.italic(),
            underline: cell.underline(),
            inverse: cell.inverse(),
        }
    }

    fn sgr(&self, out: &mut String) {
        out.push_str("\x1b[0");
        for (on, code) in [
            (self.bold, ";1"),
            (self.dim, ";2"),
            (self.italic, ";3"),
            (self.underline, ";4"),
            (self.inverse, ";7"),
        ] {
            if on {
                out.push_str(code);
            }
        }
        for (c, base) in [(self.fg, 38), (self.bg, 48)] {
            match c {
                vt100::Color::Default => {}
                vt100::Color::Idx(i) => out.push_str(&format!(";{base};5;{i}")),
                vt100::Color::Rgb(r, g, b) => out.push_str(&format!(";{base};2;{r};{g};{b}")),
            }
        }
        out.push('m');
    }

    fn shows_on_blank(&self) -> bool {
        self.bg != vt100::Color::Default || self.inverse || self.underline
    }
}

#[derive(Clone)]
struct Glyph {
    text: String,
    wide: bool,
    pen: Pen,
}

impl Glyph {
    fn width(&self) -> usize {
        if self.wide { 2 } else { 1 }
    }

    fn unwritten(&self) -> bool {
        self.text.is_empty() && !self.pen.shows_on_blank()
    }

    fn blank(&self) -> bool {
        self.text.trim().is_empty() && !self.pen.shows_on_blank()
    }
}

struct Snapshot {
    lines: Vec<Vec<Glyph>>,
    cursor: (usize, usize),
    top: (usize, usize),
    fixed: std::ops::Range<usize>,
}

fn snapshot(screen: &mut vt100::Screen) -> Snapshot {
    let (rows, cols) = screen.size();
    let (rows, cols) = (rows.get(), cols.get());
    let saved = screen.scrollback();
    screen.set_scrollback(usize::MAX);
    let back = screen.scrollback();
    let (cr, cc) = screen.cursor_position();
    let cursor_abs = back + usize::from(cr);
    let total = back + usize::from(rows);
    let wrapped: Vec<bool> = (0..total)
        .map(|abs| {
            let (offset, r) = if abs < back {
                (back - abs, 0)
            } else {
                (0, (abs - back) as u16)
            };
            screen.set_scrollback(offset);
            abs + 1 < total && screen.row_wrapped(r)
        })
        .collect();
    let mut first = cursor_abs;
    while first > 0 && wrapped[first - 1] {
        first -= 1;
    }
    let mut last = cursor_abs;
    while wrapped[last] {
        last += 1;
    }
    let mut fixed = 0..0;
    let mut lines = Vec::new();
    let mut cur: Vec<Glyph> = Vec::new();
    let mut cursor = (0, 0);
    let mut top = (0, 0);
    for (abs, &joined) in wrapped.iter().enumerate() {
        let (offset, r) = if abs < back {
            (back - abs, 0)
        } else {
            (0, (abs - back) as u16)
        };
        screen.set_scrollback(offset);
        if abs == back {
            top = (lines.len(), cur.len());
        }
        if abs == first {
            fixed = lines.len()..lines.len() + last - first + 1;
        }
        let start = cur.len();
        for c in 0..cols {
            if abs == cursor_abs && c == cc {
                cursor = (lines.len(), cur.len());
            }
            let Some(cell) = screen.cell(r, c) else {
                continue;
            };
            if cell.is_wide_continuation() {
                continue;
            }
            cur.push(Glyph {
                text: cell.contents().to_string(),
                wide: cell.is_wide(),
                pen: Pen::of(cell),
            });
        }
        if abs == cursor_abs && cc >= cols {
            cursor = (lines.len(), cur.len());
        }
        if joined && !(first..=last).contains(&abs) {
            while cur.len() > start && cur.last().is_some_and(Glyph::unwritten) {
                cur.pop();
            }
        } else {
            while cur.last().is_some_and(Glyph::blank) {
                cur.pop();
            }
            lines.push(std::mem::take(&mut cur));
        }
    }
    screen.set_scrollback(saved);
    Snapshot {
        lines,
        cursor,
        top,
        fixed,
    }
}

fn place(line: &[Glyph], cols: usize) -> Vec<(usize, usize)> {
    let mut pos = Vec::with_capacity(line.len() + 1);
    let (mut row, mut col) = (0, 0);
    for g in line {
        let w = g.width().min(cols);
        if col + w > cols {
            row += 1;
            col = 0;
        }
        pos.push((row, col));
        col += w;
    }
    pos.push((row, col));
    pos
}

fn reflow(old: &mut vt100::Screen, rows: u16, cols: u16) -> Vec<u8> {
    let (old_rows, _) = old.size();
    let grew = usize::from(rows.saturating_sub(old_rows.get()));
    let modes = old.input_mode_formatted();
    let attrs = old.attributes_formatted();
    let hidden = old.hide_cursor();
    let mut snap = snapshot(old);
    let (cl, ci) = snap.cursor;
    let blank = Glyph {
        text: String::new(),
        wide: false,
        pen: Pen::PLAIN,
    };
    if snap.lines.len() <= cl {
        snap.lines.resize(cl + 1, Vec::new());
    }
    if snap.lines[cl].len() < ci {
        snap.lines[cl].resize(ci, blank);
    }
    let (rows, cols) = (usize::from(rows.max(1)), usize::from(cols.max(1)));
    for line in &mut snap.lines[snap.fixed.clone()] {
        let mut used = 0;
        let keep = line.iter().take_while(|g| {
            used += g.width();
            used <= cols
        });
        let keep = keep.count();
        line.truncate(keep);
    }
    let placed: Vec<Vec<(usize, usize)>> = snap.lines.iter().map(|l| place(l, cols)).collect();
    let mut starts = Vec::with_capacity(placed.len());
    let mut total = 0;
    for (line, pos) in snap.lines.iter().zip(&placed) {
        starts.push(total);
        total += if line.is_empty() {
            1
        } else {
            pos[line.len() - 1].0 + 1
        };
    }
    let at = |(l, i): (usize, usize)| -> (usize, usize) {
        let pos = &placed[l];
        let (r, c) = pos[i.min(pos.len() - 1)];
        (starts[l] + r, c)
    };
    let (cursor_row, cursor_col) = at((cl, ci));
    let cursor_col = cursor_col.min(cols - 1);
    let mut top = if snap.top.0 < snap.lines.len() {
        at(snap.top).0
    } else {
        cursor_row
    };
    top = top.saturating_sub(grew).min(cursor_row);
    if cursor_row >= top + rows {
        top = cursor_row + 1 - rows;
    }
    let limit = top + rows;
    let mut out = String::from("\x1b[0m");
    let mut pen = Pen::PLAIN;
    let mut written = 0;
    for (l, line) in snap.lines.iter().enumerate() {
        if starts[l] >= limit {
            break;
        }
        if l > 0 {
            out.push_str("\r\n");
        }
        written = starts[l] + 1;
        for (g, &(r, _)) in line.iter().zip(&placed[l]) {
            if starts[l] + r >= limit {
                break;
            }
            written = starts[l] + r + 1;
            if g.pen != pen {
                pen = g.pen;
                pen.sgr(&mut out);
            }
            out.push_str(if g.text.is_empty() { " " } else { &g.text });
        }
    }
    out.push_str("\x1b[0m");
    if top > 0 {
        for _ in written..limit {
            out.push('\n');
        }
    }
    out.push_str(&format!(
        "\x1b[{};{}H",
        cursor_row - top + 1,
        cursor_col + 1
    ));
    out.push_str(&modes);
    if hidden {
        out.push_str("\x1b[?25l");
    }
    out.push_str(&attrs);
    out.into_bytes()
}

fn relayout(parser: &mut vt100::Parser<Replies>, rows: u16, cols: u16) {
    if parser.screen().alternate_screen() {
        parser.set_size(nz(rows), nz(cols));
        return;
    }
    let bytes = reflow(parser.screen_mut(), rows, cols);
    let mut fresh =
        vt100::Parser::new_with_callbacks(nz(rows), nz(cols), SCROLLBACK, Replies::default());
    fresh.process(&bytes);
    fresh.callbacks_mut().0.clear();
    *parser = fresh;
}

fn complete_len(data: &[u8]) -> usize {
    let cut = match data.iter().rposition(|&b| b == 0x1b) {
        Some(esc) if !sequence_done(&data[esc..]) => esc,
        _ => data.len(),
    };
    let head = &data[..cut];
    let from = head.len().saturating_sub(4);
    for i in (from..head.len()).rev() {
        let b = head[i];
        if b & 0xC0 == 0x80 {
            continue;
        }
        let need = match b {
            0xC0..=0xDF => 2,
            0xE0..=0xEF => 3,
            0xF0..=0xF7 => 4,
            _ => 1,
        };
        return if head.len() - i < need { i } else { cut };
    }
    cut
}

fn sequence_done(seq: &[u8]) -> bool {
    match seq.get(1) {
        None => false,
        Some(b'[') => seq[2..].iter().any(|b| (0x40..=0x7E).contains(b)),
        Some(b']') => seq[2..].contains(&0x07),
        Some(b'P' | b'_' | b'^' | b'X') => false,
        Some(0x20..=0x2F) => seq[2..].iter().any(|&b| b >= 0x30),
        Some(_) => true,
    }
}

fn fit(text: &str, wide: bool) -> String {
    let clean: String = text.chars().filter(|&c| c != '\u{200D}').collect();
    let width = clean.width();
    let ok = if wide {
        (1..=2).contains(&width)
    } else {
        width == 1 || clean.len() == 1
    };
    if ok {
        return clean;
    }
    match clean.chars().next() {
        Some(c) if c.width() == Some(if wide { 2 } else { 1 }) => c.to_string(),
        _ => " ".to_string(),
    }
}

pub struct Term {
    parser: vt100::Parser<Replies>,
    pending: Vec<u8>,
    master: Box<dyn MasterPty + Send>,
    writer: Box<dyn Write + Send>,
    size: (u16, u16),
    #[cfg(unix)]
    pid: Option<u32>,
    sel: Option<Selection>,
    last_click: Option<(Instant, (u16, u16))>,
}

const TERMUX_PREFIX: &str = "/data/data/com.termux/files/usr";

struct LoginShell {
    shell: Option<OsString>,
    prefix: Option<OsString>,
    termux: bool,
}

impl LoginShell {
    fn from_env() -> Self {
        Self {
            shell: std::env::var_os("SHELL"),
            prefix: std::env::var_os("PREFIX"),
            termux: cfg!(target_os = "android") || std::env::var_os("TERMUX_VERSION").is_some(),
        }
    }

    fn pick(&self, exists: impl Fn(&Path) -> bool) -> Option<PathBuf> {
        let declared = self
            .shell
            .as_ref()
            .filter(|shell| !shell.is_empty())
            .map(PathBuf::from);
        if let Some(shell) = declared
            && exists(&shell)
        {
            return Some(shell);
        }
        if !self.termux {
            return None;
        }
        let prefix = self
            .prefix
            .as_ref()
            .filter(|prefix| !prefix.is_empty())
            .map_or_else(|| PathBuf::from(TERMUX_PREFIX), PathBuf::from);
        ["bash", "sh"]
            .iter()
            .map(|name| prefix.join("bin").join(name))
            .find(|candidate| exists(candidate))
    }
}

fn nz(n: u16) -> NonZeroU16 {
    NonZeroU16::new(n).unwrap_or(NonZeroU16::MIN)
}

impl Term {
    pub fn spawn(rows: u16, cols: u16, cwd: &Path, tx: Sender<Msg>) -> Result<Self> {
        let pair = native_pty_system().openpty(PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        })?;
        let mut cmd = if cfg!(windows) {
            let mut c = CommandBuilder::new("powershell.exe");
            c.args([
                "-NoLogo",
                "-NoExit",
                "-Command",
                "[Console]::OutputEncoding=[Text.Encoding]::UTF8; $OutputEncoding=[Text.Encoding]::UTF8",
            ]);
            c
        } else {
            let mut c = CommandBuilder::new_default_prog();
            if let Some(shell) = LoginShell::from_env().pick(Path::is_file) {
                c.env("SHELL", shell);
            }
            c
        };
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");
        cmd.cwd(cwd);
        let mut child = pair.slave.spawn_command(cmd)?;
        #[cfg(unix)]
        let pid = child.process_id();
        drop(pair.slave);
        let mut reader = pair.master.try_clone_reader()?;
        let writer = pair.master.take_writer()?;
        std::thread::spawn(move || {
            let mut buf = [0u8; 16384];
            loop {
                match reader.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        if tx.send(Msg::Pty(buf[..n].to_vec())).is_err() {
                            return;
                        }
                    }
                }
            }
            let _ = child.wait();
            let _ = tx.send(Msg::Exit);
        });
        Ok(Self {
            parser: vt100::Parser::new_with_callbacks(
                nz(rows),
                nz(cols),
                SCROLLBACK,
                Replies::default(),
            ),
            pending: Vec::new(),
            master: pair.master,
            writer,
            size: (rows, cols),
            #[cfg(unix)]
            pid,
            sel: None,
            last_click: None,
        })
    }

    pub fn feed(&mut self, bytes: &[u8]) {
        self.sel = None;
        self.pending.extend_from_slice(bytes);
        let cut = if self.pending.len() > MAX_PENDING {
            self.pending.len()
        } else {
            complete_len(&self.pending)
        };
        let rest = self.pending.split_off(cut);
        let ready = std::mem::replace(&mut self.pending, rest);
        self.parser.process(&ready);
        let replies = std::mem::take(&mut self.parser.callbacks_mut().0);
        if !replies.is_empty() {
            self.send(&replies);
        }
    }

    pub fn send(&mut self, bytes: &[u8]) {
        let _ = self.writer.write_all(bytes);
        let _ = self.writer.flush();
    }

    pub fn resize(&mut self, rows: u16, cols: u16) {
        if self.size == (rows, cols) || rows == 0 || cols == 0 {
            return;
        }
        self.size = (rows, cols);
        self.sel = None;
        relayout(&mut self.parser, rows, cols);
        let _ = self.master.resize(PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        });
    }

    pub fn scroll(&mut self, delta: i32) {
        self.sel = None;
        let screen = self.parser.screen_mut();
        let cur = screen.scrollback() as i32;
        screen.set_scrollback((cur + delta).max(0) as usize);
    }

    #[cfg(unix)]
    pub fn busy(&self) -> bool {
        match (self.master.process_group_leader(), self.pid) {
            (Some(leader), Some(pid)) => i64::from(leader) != i64::from(pid),
            _ => false,
        }
    }

    #[cfg(not(unix))]
    pub fn busy(&self) -> bool {
        false
    }

    pub fn run(&mut self, command: &str) {
        self.sel = None;
        self.parser.screen_mut().set_scrollback(0);
        let mut out = vec![Shell::native().clear_line()];
        out.extend_from_slice(command.as_bytes());
        out.push(b'\r');
        self.send(&out);
    }

    pub fn alternate(&self) -> bool {
        self.parser.screen().alternate_screen()
    }

    pub fn paste(&mut self, text: &str) {
        self.sel = None;
        let text = &text.replace("\x1b[200~", "").replace("\x1b[201~", "");
        self.parser.screen_mut().set_scrollback(0);
        if self.parser.screen().bracketed_paste() {
            let mut out = b"\x1b[200~".to_vec();
            out.extend_from_slice(text.as_bytes());
            out.extend_from_slice(b"\x1b[201~");
            self.send(&out);
        } else {
            self.send(text.replace("\r\n", "\r").replace('\n', "\r").as_bytes());
        }
    }

    pub fn key(&mut self, key: KeyEvent) {
        self.sel = None;
        let app = self.parser.screen().application_cursor();
        if let Some(bytes) = encode_key(key, app) {
            self.parser.screen_mut().set_scrollback(0);
            self.send(&bytes);
        }
    }

    fn cell_at(&self, area: Rect, x: u16, y: u16) -> (u16, u16) {
        let (rows, cols) = self.size;
        let row = y.saturating_sub(area.y).min(rows.saturating_sub(1));
        let col = x.saturating_sub(area.x).min(cols.saturating_sub(1));
        (row, col)
    }

    pub fn select_start(&mut self, area: Rect, x: u16, y: u16) {
        let pos = self.cell_at(area, x, y);
        let double = self
            .last_click
            .is_some_and(|(t, p)| p == pos && t.elapsed() < Duration::from_millis(400));
        self.last_click = Some((Instant::now(), pos));
        self.sel = Some(Selection::at(pos));
        if !double {
            return;
        }
        self.last_click = None;
        if let Some((c0, c1)) = word_at(self.parser.screen(), pos.0, pos.1) {
            self.sel = Some(Selection {
                anchor: (pos.0, c0),
                head: (pos.0, c1),
                held: true,
                moved: true,
            });
        }
    }

    pub fn selecting(&self) -> bool {
        self.sel.is_some_and(|s| s.held)
    }

    pub fn select_drag(&mut self, area: Rect, x: u16, y: u16) {
        let pos = self.cell_at(area, x, y);
        if let Some(sel) = self.sel.as_mut().filter(|s| s.held) {
            sel.moved |= sel.head != pos;
            sel.head = pos;
        }
    }

    pub fn select_end(&mut self) -> Option<String> {
        let sel = self.sel.as_mut()?;
        sel.held = false;
        if !sel.moved {
            self.sel = None;
            return None;
        }
        self.selection_text()
    }

    pub fn selection_text(&self) -> Option<String> {
        let text = self.sel.filter(|s| s.moved)?.text(self.parser.screen());
        (!text.is_empty()).then_some(text)
    }

    pub fn cursor(&self, area: Rect) -> Option<(u16, u16)> {
        let screen = self.parser.screen();
        if screen.hide_cursor() || screen.scrollback() > 0 {
            return None;
        }
        let (r, c) = screen.cursor_position();
        (r < area.height && c < area.width).then(|| (area.x + c, area.y + r))
    }

    pub fn render(&self, area: Rect, buf: &mut Buffer) {
        paint(self.parser.screen(), self.sel, area, buf);
    }
}

fn paint(screen: &vt100::Screen, sel: Option<Selection>, area: Rect, buf: &mut Buffer) {
    for row in 0..area.height {
        for col in 0..area.width {
            let Some(cell) = screen.cell(row, col) else {
                continue;
            };
            let blank = cell.is_wide_continuation();
            let cell = if blank && col > 0 {
                screen.cell(row, col - 1).unwrap_or(cell)
            } else {
                cell
            };
            let mut style = Style::default()
                .fg(color(cell.fgcolor()))
                .bg(color(cell.bgcolor()));
            let mut m = Modifier::empty();
            if cell.bold() {
                m |= Modifier::BOLD;
            }
            if cell.dim() {
                m |= Modifier::DIM;
            }
            if cell.italic() {
                m |= Modifier::ITALIC;
            }
            if cell.underline() {
                m |= Modifier::UNDERLINED;
            }
            if cell.inverse() {
                m |= Modifier::REVERSED;
            }
            if sel.is_some_and(|s| s.moved && s.contains(row, col)) {
                m ^= Modifier::REVERSED;
            }
            style = style.add_modifier(m);
            let text = if blank {
                " ".to_string()
            } else {
                fit(cell.contents(), cell.is_wide())
            };
            let out = &mut buf[(area.x + col, area.y + row)];
            out.set_symbol(&text);
            out.set_style(style);
        }
    }
}

fn color(c: vt100::Color) -> Color {
    match c {
        vt100::Color::Default => Color::Reset,
        vt100::Color::Idx(i) => Color::Indexed(i),
        vt100::Color::Rgb(r, g, b) => Color::Rgb(r, g, b),
    }
}

fn modifier_param(m: KeyModifiers) -> u8 {
    1 + m.contains(KeyModifiers::SHIFT) as u8
        + 2 * m.contains(KeyModifiers::ALT) as u8
        + 4 * m.contains(KeyModifiers::CONTROL) as u8
}

pub fn encode_key(key: KeyEvent, app_cursor: bool) -> Option<Vec<u8>> {
    let mods = key.modifiers;
    let alt = mods.contains(KeyModifiers::ALT);
    let ctrl = mods.contains(KeyModifiers::CONTROL);
    let mp = modifier_param(mods);
    let csi = |letter: char| -> Vec<u8> {
        if mp > 1 {
            format!("\x1b[1;{mp}{letter}").into_bytes()
        } else if app_cursor {
            format!("\x1bO{letter}").into_bytes()
        } else {
            format!("\x1b[{letter}").into_bytes()
        }
    };
    let tilde = |n: u8| -> Vec<u8> {
        if mp > 1 {
            format!("\x1b[{n};{mp}~").into_bytes()
        } else {
            format!("\x1b[{n}~").into_bytes()
        }
    };
    let mut out = match key.code {
        KeyCode::Char(c) if ctrl => {
            let b = match c {
                'a'..='z' => c as u8 - b'a' + 1,
                'A'..='Z' => c as u8 - b'A' + 1,
                '@' | ' ' | '2' => 0,
                '[' | '3' => 27,
                '\\' | '4' => 28,
                ']' | '5' => 29,
                '^' | '6' => 30,
                '_' | '-' | '7' => 31,
                '?' | '8' => 127,
                _ => return None,
            };
            vec![b]
        }
        KeyCode::Char(c) => c.to_string().into_bytes(),
        KeyCode::Enter => vec![b'\r'],
        KeyCode::Backspace if ctrl => vec![0x08],
        KeyCode::Backspace => vec![0x7f],
        KeyCode::Tab => vec![b'\t'],
        KeyCode::BackTab => b"\x1b[Z".to_vec(),
        KeyCode::Esc => vec![0x1b],
        KeyCode::Up => csi('A'),
        KeyCode::Down => csi('B'),
        KeyCode::Right => csi('C'),
        KeyCode::Left => csi('D'),
        KeyCode::Home => csi('H'),
        KeyCode::End => csi('F'),
        KeyCode::Insert => tilde(2),
        KeyCode::Delete => tilde(3),
        KeyCode::PageUp => tilde(5),
        KeyCode::PageDown => tilde(6),
        KeyCode::F(n @ 1..=4) => {
            let l = (b'P' + n - 1) as char;
            if mp > 1 {
                format!("\x1b[1;{mp}{l}").into_bytes()
            } else {
                format!("\x1bO{l}").into_bytes()
            }
        }
        KeyCode::F(n) => {
            let code = match n {
                5 => 15,
                6 => 17,
                7 => 18,
                8 => 19,
                9 => 20,
                10 => 21,
                11 => 23,
                12 => 24,
                _ => return None,
            };
            tilde(code)
        }
        _ => return None,
    };
    if alt
        && matches!(
            key.code,
            KeyCode::Char(_) | KeyCode::Backspace | KeyCode::Enter
        )
    {
        out.insert(0, 0x1b);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn login(shell: Option<&str>, prefix: Option<&str>, termux: bool) -> LoginShell {
        LoginShell {
            shell: shell.map(OsString::from),
            prefix: prefix.map(OsString::from),
            termux,
        }
    }

    #[test]
    fn declared_shell_wins_when_it_exists() {
        let shell = login(Some("/usr/bin/fish"), Some("/p"), true);
        assert_eq!(shell.pick(|_| true), Some(PathBuf::from("/usr/bin/fish")));
    }

    #[test]
    fn termux_falls_back_to_prefix_bash() {
        let shell = login(Some("/bin/missing"), Some("/p"), true);
        let found = shell.pick(|path| path == Path::new("/p/bin/bash"));
        assert_eq!(found, Some(PathBuf::from("/p/bin/bash")));
        let shell = login(None, None, true);
        let found = shell.pick(|path| path.ends_with("bin/sh"));
        assert_eq!(found, Some(Path::new(TERMUX_PREFIX).join("bin").join("sh")));
    }

    #[test]
    fn desktop_without_shell_keeps_the_default() {
        assert_eq!(login(None, Some("/usr"), false).pick(|_| true), None);
        assert_eq!(login(Some(""), None, false).pick(|_| true), None);
    }

    fn screen(text: &str) -> vt100::Parser {
        let mut p = vt100::Parser::new(nz(5), nz(40), 0);
        p.process(text.as_bytes());
        p
    }

    fn sel(anchor: (u16, u16), head: (u16, u16)) -> Selection {
        Selection {
            anchor,
            head,
            held: false,
            moved: true,
        }
    }

    #[test]
    fn rango_normalizado_hacia_atras() {
        let s = sel((2, 5), (0, 3));
        assert_eq!(s.range(), ((0, 3), (2, 5)));
        assert!(s.contains(1, 0));
        assert!(!s.contains(2, 6));
        assert!(!s.contains(0, 2));
    }

    #[test]
    fn texto_sin_espacios_finales() {
        let p = screen("hola mundo   ");
        assert_eq!(sel((0, 0), (0, 15)).text(p.screen()), "hola mundo");
    }

    #[test]
    fn texto_varias_lineas() {
        let p = screen("uno   \r\ndos\r\ntres");
        assert_eq!(sel((2, 1), (0, 1)).text(p.screen()), "no\ndos\ntr");
    }

    #[test]
    fn palabra_bajo_cursor() {
        let p = screen("$ echo hola-mundo-123 x");
        assert_eq!(word_at(p.screen(), 0, 10), Some((7, 20)));
        assert_eq!(word_at(p.screen(), 0, 6), None);
    }

    fn term(rows: u16, cols: u16, text: &str) -> vt100::Parser<Replies> {
        let mut p =
            vt100::Parser::new_with_callbacks(nz(rows), nz(cols), SCROLLBACK, Replies::default());
        p.process(text.as_bytes());
        p
    }

    fn visible(p: &vt100::Parser<Replies>) -> Vec<String> {
        let cols = p.screen().size().1.get();
        p.screen()
            .rows(0, cols)
            .map(|r| r.trim_end().to_string())
            .collect()
    }

    #[test]
    fn estrechar_y_ensanchar_no_pierde_texto() {
        let line = "a".repeat(30) + "Z";
        let mut p = term(4, 40, &format!("{line}\r\n$ "));
        relayout(&mut p, 4, 10);
        assert_eq!(visible(&p), vec!["aaaaaaaaaa", "aaaaaaaaaa", "Z", "$"]);
        assert_eq!(p.screen().cursor_position(), (3, 2));
        relayout(&mut p, 4, 40);
        assert_eq!(visible(&p)[0], line);
        assert_eq!(visible(&p)[1], "$");
        assert_eq!(p.screen().cursor_position(), (1, 2));
    }

    #[test]
    fn linea_del_cursor_conserva_sus_filas_para_el_shell() {
        let mut p = term(4, 10, &format!("hola\r\n$ {}", "b".repeat(12)));
        assert_eq!(p.screen().cursor_position(), (2, 4));
        relayout(&mut p, 4, 20);
        assert_eq!(visible(&p), vec!["hola", "$ bbbbbbbb", "bbbb", ""]);
        assert_eq!(p.screen().cursor_position(), (2, 4));
        relayout(&mut p, 4, 5);
        assert_eq!(visible(&p), vec!["hola", "$ bbb", "bbbbb", "bbbb"]);
        assert_eq!(p.screen().cursor_position(), (3, 4));
    }

    #[test]
    fn encoger_filas_mantiene_el_prompt_abajo() {
        let mut p = term(6, 20, "uno\r\ndos\r\ntres\r\ncuatro\r\n$ ");
        relayout(&mut p, 3, 20);
        assert_eq!(visible(&p), vec!["tres", "cuatro", "$"]);
        assert_eq!(p.screen().cursor_position(), (2, 2));
        assert_eq!(p.screen().scrollback_len(), 2);
        p.screen_mut().set_scrollback(2);
        assert_eq!(visible(&p)[0], "uno");
    }

    #[test]
    fn crecer_filas_recupera_el_historial() {
        let text: Vec<String> = (1..=10).map(|n| n.to_string()).collect();
        let mut p = term(4, 20, &(text.join("\r\n") + "\r\n$ "));
        assert_eq!(visible(&p), vec!["8", "9", "10", "$"]);
        relayout(&mut p, 8, 20);
        assert_eq!(visible(&p), vec!["4", "5", "6", "7", "8", "9", "10", "$"]);
        assert_eq!(p.screen().cursor_position(), (7, 2));
    }

    #[test]
    fn pantalla_limpia_no_trae_historial() {
        let mut p = term(4, 20, "viejo\r\nmas\r\n\x1b[H\x1b[2J$ ");
        relayout(&mut p, 4, 12);
        assert_eq!(visible(&p)[0], "$");
        assert_eq!(p.screen().cursor_position(), (0, 2));
    }

    #[test]
    fn redimensionar_conserva_colores_y_modos() {
        let mut p = term(3, 20, "\x1b[?2004h\x1b[1;31mrojo\x1b[0m fin");
        relayout(&mut p, 3, 8);
        let cell = p.screen().cell(0, 0).unwrap();
        assert!(cell.bold());
        assert_eq!(cell.fgcolor(), vt100::Color::Idx(1));
        assert!(!p.screen().cell(0, 5).unwrap().bold());
        assert!(p.screen().bracketed_paste());
    }

    #[test]
    fn caracter_ancho_no_se_parte_al_estrechar() {
        let mut p = term(4, 10, "abcd漢字xy\r\n$ ");
        relayout(&mut p, 4, 5);
        assert_eq!(visible(&p), vec!["abcd", "漢字x", "y", "$"]);
        assert!(p.screen().cell(1, 0).unwrap().is_wide());
    }

    #[test]
    fn pantalla_alternativa_solo_cambia_tamano() {
        let mut p = term(4, 20, "\x1b[?1049hvim");
        relayout(&mut p, 2, 10);
        assert!(p.screen().alternate_screen());
        assert_eq!(p.screen().size(), (nz(2), nz(10)));
    }

    #[test]
    fn secuencias_cortadas_esperan_al_siguiente_trozo() {
        assert_eq!(complete_len(b"hola\x1b[3"), 4);
        assert_eq!(complete_len(b"hola\x1b[31m"), 9);
        assert_eq!(complete_len(b"x\x1b]0;titulo"), 1);
        assert_eq!(complete_len(b"x\x1b]0;titulo\x07"), 12);
        assert_eq!(complete_len(b"x\x1b"), 1);
        assert_eq!(complete_len("ab\u{e9}".as_bytes()), 4);
        assert_eq!(complete_len(&"ab\u{6f22}".as_bytes()[..4]), 2);
    }

    #[test]
    fn ancho_de_simbolo_coincide_con_la_celda() {
        assert_eq!(fit("a", false), "a");
        assert_eq!(fit("漢", true), "漢");
        assert_eq!(fit("\u{e0b0}", false), "\u{e0b0}");
        assert_eq!(fit("\u{1f468}\u{200d}", true), "\u{1f468}");
        assert_eq!(fit("1\u{fe0f}\u{20e3}", false).width(), 1);
        assert_eq!(fit("", false), " ");
    }

    #[test]
    fn render_rellena_la_mitad_de_los_anchos() {
        let p = term(1, 6, "\x1b[44m漢\x1b[0mab");
        let area = Rect::new(0, 0, 6, 1);
        let mut buf = Buffer::empty(area);
        paint(p.screen(), None, area, &mut buf);
        assert_eq!(buf[(0, 0)].symbol(), "漢");
        assert_eq!(buf[(1, 0)].symbol(), " ");
        assert_eq!(buf[(1, 0)].bg, Color::Indexed(4));
        assert_eq!(buf[(2, 0)].symbol(), "a");
    }
}
