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

use crate::clipboard::Clipboard;
use crate::editor::Editors;
use crate::explorer::{Action, Explorer};
use crate::projects::{Outcome, Places, ProjectStore, ProjectsScreen};
use crate::runner;
use crate::term::Term;
use crate::Msg;

const EXPLORER_WIDTH: u16 = 30;
const MIN_TERM_ROWS: u16 = 6;
const MIN_SPLIT_ROWS: u16 = 12;

#[derive(Clone, Copy, PartialEq)]
enum Focus {
    Explorer,
    Editor,
    Terminal,
}

enum Flow {
    Continue,
    Quit,
}

#[derive(Default, Clone, Copy)]
struct Areas {
    bar: Rect,
    body: Rect,
    explorer: Rect,
    separator: Rect,
    tabs: Rect,
    editor: Rect,
    hsep: Rect,
    term: Rect,
}

pub struct App {
    term: Term,
    explorer: Explorer,
    editors: Editors,
    projects: ProjectsScreen,
    project: Option<PathBuf>,
    open_armed: Option<PathBuf>,
    clipboard: Clipboard,
    quit_armed: bool,
    show_explorer: bool,
    focus: Focus,
    status: String,
    areas: Areas,
    rx: Receiver<Msg>,
    dirty: bool,
}

impl App {
    pub fn new(terminal: &DefaultTerminal, project: Option<PathBuf>) -> Result<Self> {
        let root = match &project {
            Some(p) => p.clone(),
            None => std::env::current_dir()?,
        };
        let (tx, rx) = mpsc::channel();
        let places = Places::detect();
        let store = ProjectStore::at_default(places.home());
        let mut projects = ProjectsScreen::new(places, store, tx.clone());
        if project.is_none() {
            projects.show();
        }
        let size = terminal.size()?;
        let areas = Self::layout(Rect::new(0, 0, size.width, size.height), true, false);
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
            editors: Editors::new(),
            projects,
            project,
            open_armed: None,
            clipboard: Clipboard::new(),
            quit_armed: false,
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

    fn layout(full: Rect, show_explorer: bool, has_editor: bool) -> Areas {
        let [bar, body] = Layout::vertical([Constraint::Length(1), Constraint::Fill(1)]).areas(full);
        let mut areas = Areas { bar, body, term: body, ..Default::default() };
        if show_explorer && body.width >= EXPLORER_WIDTH + 20 {
            let [explorer, separator, right] = Layout::horizontal([
                Constraint::Length(EXPLORER_WIDTH),
                Constraint::Length(1),
                Constraint::Fill(1),
            ])
            .areas(body);
            areas = Areas { bar, body, explorer, separator, term: right, ..Default::default() };
        }
        if has_editor && areas.term.height >= MIN_SPLIT_ROWS {
            let right = areas.term;
            let term_rows = (right.height * 35 / 100).max(MIN_TERM_ROWS);
            let [top, hsep, term] = Layout::vertical([
                Constraint::Fill(1),
                Constraint::Length(1),
                Constraint::Length(term_rows),
            ])
            .areas(right);
            let [tabs, editor] = Layout::vertical([Constraint::Length(1), Constraint::Fill(1)]).areas(top);
            areas = Areas { tabs, editor, hsep, term, ..areas };
        }
        areas
    }

    fn draw(&mut self, f: &mut Frame) {
        self.areas = Self::layout(f.area(), self.show_explorer, !self.editors.is_empty());
        let a = self.areas;
        self.term.resize(a.term.height, a.term.width);

        let mut title = vec![" TCode ".bold().fg(Color::Black).bg(Color::Cyan)];
        if let Some(name) = self.project.as_ref().and_then(|p| p.file_name()) {
            title.push(format!(" {} ", name.to_string_lossy()).bold().fg(Color::Cyan));
        }
        if self.status.is_empty() {
            title.push(
                "  F2 archivos · F3 editor · F4 terminal · F6 proyectos · F7 ejecutar · Ctrl+B ocultar · Ctrl+Q salir"
                    .fg(Color::DarkGray),
            );
        } else {
            title.push(format!("  {}", self.status).fg(Color::Yellow));
        }
        f.render_widget(Line::from(title).style(Style::default().bg(Color::Black)), a.bar);

        if self.projects.visible() {
            if let Some(pos) = self.projects.render(a.body, f.buffer_mut()) {
                f.set_cursor_position(pos);
            }
            return;
        }
        if !a.explorer.is_empty() {
            self.explorer.render(a.explorer, f.buffer_mut(), self.focus == Focus::Explorer);
            let sep = Style::default().fg(Color::Indexed(238)).bg(Color::Indexed(234));
            for y in a.separator.top()..a.separator.bottom() {
                f.buffer_mut()[(a.separator.x, y)].set_symbol("│").set_style(sep);
            }
        }
        self.draw_editor(f);
        self.term.render(a.term, f.buffer_mut());
        if self.focus == Focus::Terminal {
            if let Some(pos) = self.term.cursor(a.term) {
                f.set_cursor_position(pos);
            }
        }
    }

    fn draw_editor(&mut self, f: &mut Frame) {
        let a = self.areas;
        if a.editor.is_empty() {
            return;
        }
        self.editors.render_tabs(a.tabs, f.buffer_mut());
        let focused = self.focus == Focus::Editor;
        self.editors.render(a.editor, f.buffer_mut(), focused);
        let line = Style::default().fg(Color::Indexed(238)).bg(Color::Indexed(234));
        for x in a.hsep.left()..a.hsep.right() {
            f.buffer_mut()[(x, a.hsep.y)].set_symbol("─").set_style(line);
        }
        if focused {
            if let Some(pos) = self.editors.cursor() {
                f.set_cursor_position(pos);
            }
        }
    }

    fn handle(&mut self, msg: Msg) -> Flow {
        match msg {
            Msg::Exit => return Flow::Quit,
            Msg::Pty(bytes) => self.term.feed(&bytes),
            Msg::Account(user) => self.projects.set_user(user),
            Msg::Repos(result) => self.projects.set_repos(result),
            Msg::Input(Event::Key(k)) if k.kind != KeyEventKind::Release => return self.on_key(k),
            Msg::Input(Event::Paste(s)) => self.on_paste(&s),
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

    fn on_paste(&mut self, text: &str) {
        if self.projects.visible() {
            self.projects.paste(text);
            return;
        }
        match self.editors.active_mut() {
            Some(editor) if self.focus == Focus::Editor => editor.insert_text(text),
            _ => self.term.paste(text),
        }
    }

    fn toggle_projects(&mut self) {
        if self.projects.visible() {
            self.close_projects();
        } else {
            self.projects.show();
        }
    }

    fn close_projects(&mut self) {
        if self.project.is_some() {
            self.projects.hide();
        } else {
            self.status = "Elige un proyecto para continuar".into();
        }
    }

    fn apply(&mut self, outcome: Outcome) {
        match outcome {
            Outcome::None => {}
            Outcome::Close => self.close_projects(),
            Outcome::Status(text) => self.status = text,
            Outcome::Open(path) => self.open_project(path),
            Outcome::Run { command, note } => self.run_in_terminal(&command, note),
        }
    }

    fn run_in_terminal(&mut self, command: &str, note: String) {
        if self.term.busy() {
            self.status = "La terminal está ocupada con otro programa".into();
            return;
        }
        self.term.run(command);
        self.projects.hide();
        self.set_focus(Focus::Terminal);
        self.status = note;
    }

    fn open_project(&mut self, path: PathBuf) {
        if self.editors.any_modified() && self.open_armed.as_ref() != Some(&path) {
            self.status = "Hay cambios sin guardar: repite la acción para abrir el proyecto y descartarlos".into();
            self.open_armed = Some(path);
            return;
        }
        self.open_armed = None;
        let root = path.canonicalize().unwrap_or(path);
        let _ = self.projects.remember(&root);
        self.enter_folder(&root);
        self.explorer = Explorer::new(root.clone());
        self.editors = Editors::new();
        self.project = Some(root);
        self.projects.hide();
        self.show_explorer = true;
        self.focus = Focus::Explorer;
    }

    fn enter_folder(&mut self, root: &std::path::Path) {
        if self.term.busy() {
            self.status = "La terminal está ocupada: no se cambió su carpeta".into();
            return;
        }
        self.term.run(&format!("cd -- {}", runner::quote_str(&root.to_string_lossy())));
    }

    fn on_projects_key(&mut self, k: KeyEvent) -> Flow {
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        match k.code {
            KeyCode::Char('q') if ctrl => return self.request_quit(),
            KeyCode::F(6) => self.close_projects(),
            KeyCode::Char('v') if ctrl => {
                if let Some(text) = self.clipboard.paste() {
                    self.projects.paste(&text);
                }
            }
            _ => {
                let outcome = self.projects.key(k);
                self.apply(outcome);
            }
        }
        Flow::Continue
    }

    fn on_action(&mut self, action: Action) {
        if let Action::Open(path) = action {
            match self.editors.open(&path) {
                Ok(()) => self.focus = Focus::Editor,
                Err(reason) => {
                    let rel = path.strip_prefix(self.explorer.root()).unwrap_or(&path);
                    self.status = format!("No se abrió {}: {reason}", rel.display());
                }
            }
        }
    }

    fn focus_editor(&mut self) {
        if self.editors.is_empty() {
            self.status = "No hay archivos abiertos".into();
        } else {
            self.set_focus(Focus::Editor);
        }
    }

    fn save(&mut self) {
        self.status = match self.editors.save_active() {
            Ok(name) => format!("Guardado: {name}"),
            Err(e) => format!("Error al guardar: {e}"),
        };
    }

    fn close_tab(&mut self) {
        if let Some(msg) = self.editors.close_active() {
            self.status = msg.into();
        } else if self.editors.is_empty() {
            self.set_focus(Focus::Explorer);
        }
    }

    fn run_file(&mut self) {
        let root = self.explorer.root().to_path_buf();
        let Some(editor) = self.editors.active_mut() else {
            self.status = "Abre un archivo para ejecutarlo".into();
            return;
        };
        let path = editor.path().to_path_buf();
        let Some(command) = runner::command_for(&path, &root) else {
            let ext = path.extension().map(|e| format!(".{}", e.to_string_lossy()));
            self.status = format!("No sé cómo ejecutar {}", ext.unwrap_or_else(|| editor.name().to_string()));
            return;
        };
        if editor.modified() {
            if let Err(e) = editor.save() {
                self.status = format!("Error al guardar: {e}");
                return;
            }
        }
        if self.term.busy() {
            self.status = "La terminal está ocupada con otro programa".into();
            return;
        }
        self.term.run(&command);
    }

    fn copy(&mut self, cut: bool) {
        let Some(editor) = self.editors.active_mut() else { return };
        let text = if cut { editor.cut_selection() } else { editor.selected_text() };
        if let Some(text) = text {
            self.clipboard.copy(&text);
        }
    }

    fn paste_clipboard(&mut self) {
        if let Some(text) = self.clipboard.paste() {
            self.on_paste(&text);
        }
    }

    fn request_quit(&mut self) -> Flow {
        if self.editors.any_modified() && !self.quit_armed {
            self.quit_armed = true;
            self.status = "Hay cambios sin guardar: Ctrl+Q otra vez para salir".into();
            return Flow::Continue;
        }
        Flow::Quit
    }

    fn on_key(&mut self, k: KeyEvent) -> Flow {
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        let shift = k.modifiers.contains(KeyModifiers::SHIFT);
        let in_editor = self.focus == Focus::Editor;
        if !(ctrl && k.code == KeyCode::Char('w')) {
            self.editors.disarm();
        }
        if !(ctrl && k.code == KeyCode::Char('q')) {
            self.quit_armed = false;
        }
        if !(self.projects.visible() && k.code == KeyCode::Enter) {
            self.open_armed = None;
        }
        self.status.clear();
        if self.projects.visible() {
            return self.on_projects_key(k);
        }
        match k.code {
            KeyCode::Char('q') if ctrl => return self.request_quit(),
            KeyCode::F(2) => self.set_focus(Focus::Explorer),
            KeyCode::F(3) => self.focus_editor(),
            KeyCode::F(4) => self.set_focus(Focus::Terminal),
            KeyCode::F(6) => self.toggle_projects(),
            KeyCode::Char('b') if ctrl => {
                self.show_explorer = !self.show_explorer;
                self.set_focus(if self.show_explorer { Focus::Explorer } else { Focus::Terminal });
            }
            KeyCode::Char('s') if ctrl && in_editor => self.save(),
            KeyCode::Char('w') if ctrl && in_editor => self.close_tab(),
            KeyCode::F(7) => self.run_file(),
            KeyCode::Char('c') if ctrl && in_editor => self.copy(false),
            KeyCode::Char('x') if ctrl && in_editor => self.copy(true),
            KeyCode::Char('v') if ctrl && self.focus != Focus::Explorer => self.paste_clipboard(),
            _ if self.focus == Focus::Explorer => {
                let action = self.explorer.key(k);
                self.on_action(action);
            }
            _ if in_editor => {
                if let Some(editor) = self.editors.active_mut() {
                    editor.key(k);
                }
            }
            KeyCode::PageUp if shift => self.term.scroll(10),
            KeyCode::PageDown if shift => self.term.scroll(-10),
            _ => self.term.key(k),
        }
        Flow::Continue
    }

    fn on_mouse(&mut self, m: MouseEvent) {
        if self.projects.visible() {
            let outcome = self.projects.mouse(m);
            self.apply(outcome);
            return;
        }
        let pos = Position::new(m.column, m.row);
        let in_explorer = self.areas.explorer.contains(pos);
        let in_term = self.areas.term.contains(pos);
        let in_tabs = self.areas.tabs.contains(pos);
        let in_editor = self.areas.editor.contains(pos);
        match m.kind {
            MouseEventKind::Down(MouseButton::Left) if in_tabs => {
                if let Some(i) = self.editors.tab_at(m.column) {
                    self.editors.activate(i);
                    self.set_focus(Focus::Editor);
                }
            }
            MouseEventKind::Down(MouseButton::Left) if in_editor => {
                self.set_focus(Focus::Editor);
                self.editors.mouse_down(m.column, m.row);
            }
            MouseEventKind::Drag(MouseButton::Left) => self.editors.mouse_drag(m.column, m.row),
            MouseEventKind::Up(MouseButton::Left) => self.editors.mouse_up(),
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
                } else if in_editor {
                    self.editors.scroll(if up { -3 } else { 3 });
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
