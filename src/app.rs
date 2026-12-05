use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver};

use anyhow::Result;
use ratatui::crossterm::event::{
    self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent,
    MouseEventKind,
};
use ratatui::layout::{Constraint, Layout, Position, Rect};
use ratatui::style::{Color, Style, Stylize};
use ratatui::text::Line;
use ratatui::{DefaultTerminal, Frame};

use crate::explorer::{Action, Explorer};
use crate::term::Term;
use crate::Msg;

const EXPLORER_WIDTH: u16 = 30;

#[derive(Clone, Copy, PartialEq)]
enum Focus {
    Explorer,
    Terminal,
}

enum Flow {
    Continue,
    Quit,
}

#[derive(Default, Clone, Copy)]
struct Areas {
    bar: Rect,
    explorer: Rect,
    separator: Rect,
    term: Rect,
}

pub struct App {
    term: Term,
    explorer: Explorer,
    show_explorer: bool,
    focus: Focus,
    status: String,
    areas: Areas,
    rx: Receiver<Msg>,
    dirty: bool,
}

impl App {
    pub fn new(terminal: &DefaultTerminal, root: PathBuf) -> Result<Self> {
        let (tx, rx) = mpsc::channel();
        let size = terminal.size()?;
        let areas = Self::layout(Rect::new(0, 0, size.width, size.height), true);
        let term = Term::spawn(areas.term.height, areas.term.width, &root, tx.clone())?;
        std::thread::spawn(move || {
            while let Ok(ev) = event::read() {
                if tx.send(Msg::Input(ev)).is_err() {
                    break;
                }
            }
        });
        Ok(Self {
            term,
            explorer: Explorer::new(root),
            show_explorer: true,
            focus: Focus::Explorer,
            status: String::new(),
            areas,
            rx,
            dirty: true,
        })
    }

    pub fn run(&mut self, terminal: &mut DefaultTerminal) -> Result<()> {
        loop {
            if self.dirty {
                terminal.draw(|f| self.draw(f))?;
                self.dirty = false;
            }
            let first = self.rx.recv()?;
            let batch: Vec<Msg> = std::iter::once(first).chain(self.rx.try_iter()).collect();
            for msg in batch {
                if let Flow::Quit = self.handle(msg) {
                    return Ok(());
                }
                self.dirty = true;
            }
        }
    }

    fn layout(full: Rect, show_explorer: bool) -> Areas {
        let [bar, body] = Layout::vertical([Constraint::Length(1), Constraint::Fill(1)]).areas(full);
        if !show_explorer || body.width < EXPLORER_WIDTH + 20 {
            return Areas { bar, term: body, ..Default::default() };
        }
        let [explorer, separator, term] = Layout::horizontal([
            Constraint::Length(EXPLORER_WIDTH),
            Constraint::Length(1),
            Constraint::Fill(1),
        ])
        .areas(body);
        Areas { bar, explorer, separator, term }
    }

    fn draw(&mut self, f: &mut Frame) {
        self.areas = Self::layout(f.area(), self.show_explorer);
        let a = self.areas;
        self.term.resize(a.term.height, a.term.width);

        let mut title = vec![
            " TCode ".bold().fg(Color::Black).bg(Color::Cyan),
            "  F2 archivos · F4 terminal · Ctrl+B ocultar · Ctrl+Q salir".fg(Color::DarkGray),
        ];
        if !self.status.is_empty() {
            title.push(format!("  {}", self.status).fg(Color::Yellow));
        }
        f.render_widget(Line::from(title).style(Style::default().bg(Color::Black)), a.bar);

        if !a.explorer.is_empty() {
            self.explorer.render(a.explorer, f.buffer_mut(), self.focus == Focus::Explorer);
            let sep = Style::default().fg(Color::Indexed(238)).bg(Color::Indexed(234));
            for y in a.separator.top()..a.separator.bottom() {
                f.buffer_mut()[(a.separator.x, y)].set_symbol("│").set_style(sep);
            }
        }
        self.term.render(a.term, f.buffer_mut());
        if self.focus == Focus::Terminal {
            if let Some(pos) = self.term.cursor(a.term) {
                f.set_cursor_position(pos);
            }
        }
    }

    fn handle(&mut self, msg: Msg) -> Flow {
        match msg {
            Msg::Exit => return Flow::Quit,
            Msg::Pty(bytes) => self.term.feed(&bytes),
            Msg::Input(Event::Key(k)) if k.kind != KeyEventKind::Release => return self.on_key(k),
            Msg::Input(Event::Paste(s)) => self.term.paste(&s),
            Msg::Input(Event::Mouse(m)) => self.on_mouse(m),
            Msg::Input(_) => {}
        }
        Flow::Continue
    }

    fn set_focus(&mut self, focus: Focus) {
        if focus == Focus::Explorer {
            self.show_explorer = true;
            if self.focus != Focus::Explorer {
                self.explorer.refresh();
            }
        }
        self.focus = focus;
    }

    fn on_action(&mut self, action: Action) {
        if let Action::Open(path) = action {
            let rel = path.strip_prefix(self.explorer.root()).unwrap_or(&path);
            self.status = format!("{} (el editor llega en el próximo paso)", rel.display());
        }
    }

    fn on_key(&mut self, k: KeyEvent) -> Flow {
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        let shift = k.modifiers.contains(KeyModifiers::SHIFT);
        match k.code {
            KeyCode::Char('q') if ctrl => return Flow::Quit,
            KeyCode::F(2) => self.set_focus(Focus::Explorer),
            KeyCode::F(4) => self.set_focus(Focus::Terminal),
            KeyCode::Char('b') if ctrl => {
                self.show_explorer = !self.show_explorer;
                self.set_focus(if self.show_explorer { Focus::Explorer } else { Focus::Terminal });
            }
            _ if self.focus == Focus::Explorer => {
                let action = self.explorer.key(k);
                self.on_action(action);
            }
            KeyCode::PageUp if shift => self.term.scroll(10),
            KeyCode::PageDown if shift => self.term.scroll(-10),
            _ => self.term.key(k),
        }
        Flow::Continue
    }

    fn on_mouse(&mut self, m: MouseEvent) {
        let pos = Position::new(m.column, m.row);
        let in_explorer = self.areas.explorer.contains(pos);
        let in_term = self.areas.term.contains(pos);
        match m.kind {
            MouseEventKind::Down(MouseButton::Left) if in_explorer => {
                self.set_focus(Focus::Explorer);
                let action = self.explorer.click(m.row - self.areas.explorer.y);
                self.on_action(action);
            }
            MouseEventKind::Down(_) if in_term => self.set_focus(Focus::Terminal),
            MouseEventKind::ScrollUp | MouseEventKind::ScrollDown => {
                let up = m.kind == MouseEventKind::ScrollUp;
                if in_explorer {
                    self.explorer.scroll(if up { -3 } else { 3 });
                } else if in_term && self.term.alternate() {
                    let code = if up { KeyCode::Up } else { KeyCode::Down };
                    for _ in 0..3 {
                        self.term.key(code.into());
                    }
                } else if in_term {
                    self.term.scroll(if up { 3 } else { -3 });
                }
            }
            _ => {}
        }
    }
}
