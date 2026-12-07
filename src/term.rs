use std::io::{Read, Write};
use std::num::NonZeroU16;
use std::path::Path;
use std::sync::mpsc::Sender;

use anyhow::Result;
use portable_pty::{native_pty_system, CommandBuilder, MasterPty, PtySize};
use ratatui::buffer::Buffer;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};

use crate::shell::Shell;
use crate::Msg;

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
                self.0.extend_from_slice(format!("\x1b[{};{}R", r + 1, c + 1).as_bytes());
            }
            _ => {}
        }
    }
}

pub struct Term {
    parser: vt100::Parser<Replies>,
    master: Box<dyn MasterPty + Send>,
    writer: Box<dyn Write + Send>,
    size: (u16, u16),
    pid: Option<u32>,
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
            // PowerShell viene en todo Windows; la salida en UTF-8 evita tildes rotas.
            let mut c = CommandBuilder::new("powershell.exe");
            c.args([
                "-NoLogo",
                "-NoExit",
                "-Command",
                "[Console]::OutputEncoding=[Text.Encoding]::UTF8; $OutputEncoding=[Text.Encoding]::UTF8",
            ]);
            c
        } else {
            CommandBuilder::new_default_prog()
        };
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");
        cmd.cwd(cwd);
        let mut child = pair.slave.spawn_command(cmd)?;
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
            parser: vt100::Parser::new_with_callbacks(nz(rows), nz(cols), 5000, Replies::default()),
            master: pair.master,
            writer,
            size: (rows, cols),
            pid,
        })
    }

    pub fn feed(&mut self, bytes: &[u8]) {
        self.parser.process(bytes);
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
        self.parser.set_size(nz(rows), nz(cols));
        let _ = self.master.resize(PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        });
    }

    pub fn scroll(&mut self, delta: i32) {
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
        let app = self.parser.screen().application_cursor();
        if let Some(bytes) = encode_key(key, app) {
            self.parser.screen_mut().set_scrollback(0);
            self.send(&bytes);
        }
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
        let screen = self.parser.screen();
        for row in 0..area.height {
            for col in 0..area.width {
                let Some(cell) = screen.cell(row, col) else { continue };
                if cell.is_wide_continuation() {
                    continue;
                }
                let mut style = Style::default().fg(color(cell.fgcolor())).bg(color(cell.bgcolor()));
                let mut m = Modifier::empty();
                if cell.bold() { m |= Modifier::BOLD; }
                if cell.dim() { m |= Modifier::DIM; }
                if cell.italic() { m |= Modifier::ITALIC; }
                if cell.underline() { m |= Modifier::UNDERLINED; }
                if cell.inverse() { m |= Modifier::REVERSED; }
                style = style.add_modifier(m);
                let text = cell.contents();
                let out = &mut buf[(area.x + col, area.y + row)];
                out.set_symbol(if text.is_empty() { " " } else { text });
                out.set_style(style);
            }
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
            if mp > 1 { format!("\x1b[1;{mp}{l}").into_bytes() } else { format!("\x1bO{l}").into_bytes() }
        }
        KeyCode::F(n) => {
            let code = match n {
                5 => 15, 6 => 17, 7 => 18, 8 => 19, 9 => 20, 10 => 21, 11 => 23, 12 => 24,
                _ => return None,
            };
            tilde(code)
        }
        _ => return None,
    };
    if alt && matches!(key.code, KeyCode::Char(_) | KeyCode::Backspace | KeyCode::Enter) {
        out.insert(0, 0x1b);
    }
    Some(out)
}
