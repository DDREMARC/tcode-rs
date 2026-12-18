use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};

use anyhow::Result;
use ratatui::crossterm::event::{
    self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent,
    MouseEventKind,
};
use ratatui::layout::{Position, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::{DefaultTerminal, Frame};

use crate::Msg;
use crate::about::{About, Welcome};
use crate::clipboard::Clipboard;
use crate::editor::Editors;
use crate::explorer::{Action, Ask, Explorer};
use crate::files::Files;
use crate::layout::{Areas, PaneEvent, Panes};
use crate::menu::Menu;
use crate::prefs::Prefs;
use crate::projects::{Json, Outcome, Places, ProjectStore, ProjectsScreen};
use crate::runner;
use crate::splash::{Logo, Splash};
use crate::tabs::TabHit;
use crate::term::Term;
use crate::theme::Theme;

const CHIPS: &[(&str, &str)] = &[
    ("F1", "ayuda"),
    ("F6", "proyectos"),
    ("F3", "editor"),
    ("F4", "terminal"),
];

const EXPLORER_HINTS: &[(&str, &str)] = &[
    ("n", "archivo"),
    ("N", "carpeta"),
    ("R", "renombrar"),
    ("Supr", "borrar"),
    ("/", "buscar"),
    ("r", "recargar"),
    ("F7", "ejecutar"),
    ("F9", "tema"),
    ("Ctrl+B", "ocultar"),
    ("Ctrl+J", "terminal"),
    ("Ctrl+K", "zen"),
];

const EDITOR_HINTS: &[(&str, &str)] = &[
    ("Ctrl+S", "guardar"),
    ("Ctrl+F", "buscar"),
    ("F7", "ejecutar"),
    ("F9", "tema"),
    ("Ctrl+B", "archivos"),
    ("Ctrl+J", "terminal"),
    ("Ctrl+K", "zen"),
    ("Ctrl+W", "cerrar"),
];

const EMPTY_EDITOR_HINTS: &[(&str, &str)] = &[
    ("F2", "archivos"),
    ("F9", "tema"),
    ("Ctrl+J", "terminal"),
    ("Ctrl+K", "zen"),
];

const TERM_HINTS: &[(&str, &str)] = &[
    ("F7", "ejecutar"),
    ("F8", "mover"),
    ("F9", "tema"),
    ("Ctrl+J", "ocultar"),
    ("Ctrl+B", "archivos"),
    ("Ctrl+K", "zen"),
];

const PROJECT_HINTS: &[(&str, &str)] = &[("F6", "volver")];

const QUIT: &str = "Ctrl+Q";

const MENU: (&str, &str) = ("F10", "menú");

struct Button {
    area: Rect,
    key: KeyEvent,
}

impl Button {
    fn width(key: &str, label: &str) -> u16 {
        (key.chars().count() + label.chars().count() + 3) as u16
    }

    fn render(
        f: &mut Frame,
        area: Rect,
        key: &str,
        label: &str,
        theme: &Theme,
        active: bool,
    ) -> Self {
        let (key_style, label_style) = if active {
            let style = Style::default().fg(theme.on_main).bg(theme.main);
            (style.add_modifier(Modifier::BOLD), style)
        } else {
            (theme.button_key(), theme.button_label())
        };
        let line = Line::from(vec![
            Span::styled(format!(" {key}"), key_style),
            Span::styled(format!(" {label} "), label_style),
        ]);
        f.render_widget(line, area);
        Self {
            area,
            key: key_event(key),
        }
    }
}

fn key_event(name: &str) -> KeyEvent {
    if let Some(c) = name.strip_prefix("Ctrl+").and_then(|c| c.chars().next()) {
        return KeyEvent::new(KeyCode::Char(c.to_ascii_lowercase()), KeyModifiers::CONTROL);
    }
    if let Some(n) = name.strip_prefix('F').and_then(|n| n.parse().ok()) {
        return KeyCode::F(n).into();
    }
    match name {
        "Supr" => KeyCode::Delete.into(),
        _ => {
            let c = name.chars().next().unwrap_or(' ');
            let shift = if c.is_uppercase() {
                KeyModifiers::SHIFT
            } else {
                KeyModifiers::NONE
            };
            KeyEvent::new(KeyCode::Char(c), shift)
        }
    }
}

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

enum Modal {
    Input { ask: Ask, text: String },
    Confirm(PathBuf),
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
    focus: Focus,
    status: String,
    panes: Panes,
    theme: Theme,
    store: ProjectStore,
    rx: Receiver<Msg>,
    splash: Option<Splash>,
    about: About,
    menu: Menu,
    modal: Option<Modal>,
    last_find: String,
    buttons: Vec<Button>,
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
        if let Some(dir) = store.dir() {
            Logo::init(dir);
        }
        let icons = store.ui().and_then(|ui| ui.get("icons").cloned()) != Some(Json::Bool(false));
        let prefs = Prefs::from_json(store.ui().as_ref());
        let theme = Theme::by_name(&prefs.theme);
        let mut panes = Panes::new(prefs.sizes);
        let mut projects = ProjectsScreen::new(places, store.clone(), tx.clone());
        if project.is_none() {
            projects.show();
        }
        let size = terminal.size()?;
        let areas = panes.layout(Rect::new(0, 0, size.width, size.height));
        Editors::preload(tx.clone());
        let splash = Splash::start(tx.clone());
        let shell = if areas.term_inner.is_empty() {
            areas.body
        } else {
            areas.term_inner
        };
        let term = Term::spawn(shell.height.max(1), shell.width.max(1), &root, tx.clone())?;
        std::thread::spawn(move || {
            while let Ok(ev) = event::read() {
                if tx.send(Msg::Input(ev)).is_err() {
                    break;
                }
            }
        });
        Ok(Self {
            term,
            explorer: Explorer::new(root).with_icons(icons),
            editors: Editors::new(theme.syntect),
            projects,
            project,
            open_armed: None,
            clipboard: Clipboard::new(),
            quit_armed: false,
            focus: if panes.explorer_shown() {
                Focus::Explorer
            } else {
                Focus::Editor
            },
            status: String::new(),
            panes,
            theme,
            store,
            rx,
            splash: Some(splash),
            about: About::new(),
            menu: Menu::new(),
            modal: None,
            last_find: String::new(),
            buttons: Vec::new(),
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

    fn draw(&mut self, f: &mut Frame) {
        self.panes.set_term_focused(self.focus == Focus::Terminal);
        let a = self.panes.layout(f.area());
        self.term.resize(a.term_inner.height, a.term_inner.width);
        if let Some(splash) = &self.splash {
            splash.render(f.area(), f.buffer_mut(), &self.theme);
            return;
        }
        self.draw_bar(f, a.bar);
        self.draw_status(f, a.status);
        if self.projects.visible() {
            self.draw_projects(f, a.body);
        } else {
            self.draw_explorer(f, &a);
            self.draw_editor(f, &a);
            self.draw_terminal(f, &a);
        }
        if self.about.visible() {
            self.about.render(a.body, f.buffer_mut(), &self.theme);
        }
        if self.menu.visible() {
            self.menu.render(a.body, f.buffer_mut(), &self.theme);
        }
    }

    fn hints(&self) -> &'static [(&'static str, &'static str)] {
        if self.projects.visible() {
            return PROJECT_HINTS;
        }
        match self.focus {
            Focus::Explorer => EXPLORER_HINTS,
            Focus::Editor if self.editors.is_empty() => EMPTY_EDITOR_HINTS,
            Focus::Editor => EDITOR_HINTS,
            Focus::Terminal => TERM_HINTS,
        }
    }

    fn active_chip(&self) -> Option<&'static str> {
        if self.menu.visible() {
            return Some(MENU.0);
        }
        if self.about.visible() {
            return Some("F1");
        }
        if self.projects.visible() {
            return Some("F6");
        }
        match self.focus {
            Focus::Editor => Some("F3"),
            Focus::Terminal => Some("F4"),
            Focus::Explorer => None,
        }
    }

    fn bar_head(&self) -> Line<'static> {
        let theme = &self.theme;
        let pill = Style::default()
            .fg(theme.on_main)
            .bg(theme.main)
            .add_modifier(Modifier::BOLD);
        let mut spans = vec![Span::styled(" TCode ", pill)];
        if let Some(name) = self.project.as_ref().and_then(|p| p.file_name()) {
            spans.push(Span::styled(" · ", Style::default().fg(theme.dim)));
            let style = Style::default().fg(theme.main).add_modifier(Modifier::BOLD);
            spans.push(Span::styled(format!("{} ", name.to_string_lossy()), style));
        }
        if self.panes.zen() {
            spans.push(Span::styled(" zen ", Style::default().fg(theme.dim)));
        }
        Line::from(spans)
    }

    fn draw_bar(&mut self, f: &mut Frame, bar: Rect) {
        let head = self.bar_head();
        let mut x = bar.x + head.width() as u16 + 1;
        f.render_widget(head, bar);
        self.buttons.clear();
        let quit = Button::width(QUIT, "salir");
        let menu = Button::width(MENU.0, MENU.1);
        let menu_x = bar.right().saturating_sub(quit + 1 + menu);
        let end = menu_x.saturating_sub(1);
        let active = self.active_chip();
        for (key, label) in CHIPS {
            let width = Button::width(key, label);
            if x + width > end {
                break;
            }
            let area = Rect::new(x, bar.y, width, 1);
            self.buttons.push(Button::render(
                f,
                area,
                key,
                label,
                &self.theme,
                active == Some(*key),
            ));
            x += width + 1;
        }
        if menu_x >= bar.x && bar.width >= quit + 1 + menu {
            let area = Rect::new(menu_x, bar.y, menu, 1);
            self.buttons.push(Button::render(
                f,
                area,
                MENU.0,
                MENU.1,
                &self.theme,
                active == Some(MENU.0),
            ));
        }
        if bar.width >= quit {
            let area = Rect::new(bar.right() - quit, bar.y, quit, 1);
            self.buttons
                .push(Button::render(f, area, QUIT, "salir", &self.theme, false));
        }
    }

    fn draw_status(&mut self, f: &mut Frame, area: Rect) {
        let theme = &self.theme;
        if let Some(text) = self.prompt_text() {
            let span = Span::styled(
                format!(" {text}"),
                Style::default().fg(theme.main).add_modifier(Modifier::BOLD),
            );
            f.render_widget(Line::from(span), area);
            return;
        }
        let mut x = area.x + 1;
        if !self.status.is_empty() {
            let line = Line::from(Span::styled(
                format!(" {}", self.status),
                Style::default().fg(theme.warn),
            ));
            x = area
                .x
                .saturating_add(u16::try_from(line.width()).unwrap_or(u16::MAX))
                .saturating_add(2);
            f.render_widget(line, area);
        }
        for (key, label) in self.hints() {
            let width = Button::width(key, label);
            if x.saturating_add(width) > area.right() {
                break;
            }
            let rect = Rect::new(x, area.y, width, 1);
            self.buttons
                .push(Button::render(f, rect, key, label, &self.theme, false));
            x += width + 1;
        }
    }

    fn draw_projects(&mut self, f: &mut Frame, body: Rect) {
        let block = self.theme.frame(" Proyectos ", true);
        let inner = block.inner(body);
        f.render_widget(block, body);
        if let Some(pos) = self.projects.render(inner, f.buffer_mut(), &self.theme) {
            f.set_cursor_position(pos);
        }
    }

    fn draw_explorer(&mut self, f: &mut Frame, a: &Areas) {
        if a.explorer.is_empty() {
            return;
        }
        let focused = self.focus == Focus::Explorer;
        f.render_widget(self.theme.frame(" Archivos ", focused), a.explorer);
        self.explorer
            .render(a.explorer_inner, f.buffer_mut(), focused, &self.theme);
    }

    fn draw_editor(&mut self, f: &mut Frame, a: &Areas) {
        if a.editor.is_empty() {
            return;
        }
        let focused = self.focus == Focus::Editor;
        let title = if self.editors.is_empty() {
            " Editor "
        } else {
            ""
        };
        f.render_widget(self.theme.frame(title, focused), a.editor);
        if self.editors.is_empty() {
            Welcome::render(a.editor_inner, f.buffer_mut(), &self.theme);
        }
        let tabs = Rect::new(
            a.editor.x + 2,
            a.editor.y,
            a.editor.width.saturating_sub(4),
            1,
        );
        self.editors.render_tabs(tabs, f.buffer_mut(), &self.theme);
        self.editors
            .render(a.editor_inner, f.buffer_mut(), focused, &self.theme);
        if let Some(position) = self.editors.position() {
            let text = format!(" {position} ");
            let width = text.chars().count() as u16;
            if a.editor.width > width + 4 {
                let style = Style::default().fg(if focused {
                    self.theme.main
                } else {
                    self.theme.dim
                });
                f.buffer_mut().set_string(
                    a.editor.right() - width - 2,
                    a.editor.bottom() - 1,
                    text,
                    style,
                );
            }
        }
        if focused && let Some(pos) = self.editors.cursor() {
            f.set_cursor_position(pos);
        }
    }

    fn draw_terminal(&mut self, f: &mut Frame, a: &Areas) {
        if a.term.is_empty() {
            return;
        }
        let focused = self.focus == Focus::Terminal;
        f.render_widget(self.theme.frame(" Terminal ", focused), a.term);
        self.term.render(a.term_inner, f.buffer_mut());
        if focused && let Some(pos) = self.term.cursor(a.term_inner) {
            f.set_cursor_position(pos);
        }
    }

    fn handle(&mut self, msg: Msg) -> Flow {
        match msg {
            Msg::Exit if !self.editors.any_modified() => return Flow::Quit,
            Msg::Exit => {
                self.status =
                    "La terminal se cerró y hay cambios sin guardar: guarda y sal con Ctrl+Q".into()
            }
            Msg::Pty(bytes) => self.term.feed(&bytes),
            Msg::Tick => self.on_tick(),
            Msg::Loaded => self.on_loaded(),
            Msg::Input(ev) if self.splash.is_some() => self.on_splash_input(&ev),
            Msg::Account(user) => self.projects.set_user(user),
            Msg::Repos(result) => self.projects.set_repos(result),
            Msg::Input(Event::Key(k)) if k.kind != KeyEventKind::Release => return self.on_key(k),
            Msg::Input(Event::Paste(s)) => self.on_paste(&s),
            Msg::Input(Event::Mouse(m)) => return self.on_mouse(m),
            Msg::Input(_) => {}
        }
        Flow::Continue
    }

    fn on_tick(&mut self) {
        if self.splash.as_ref().is_some_and(Splash::done) {
            self.splash = None;
        }
    }

    fn on_loaded(&mut self) {
        if let Some(splash) = &mut self.splash {
            splash.mark_loaded();
        }
    }

    fn on_splash_input(&mut self, ev: &Event) {
        let pressed = match ev {
            Event::Key(k) => k.kind != KeyEventKind::Release,
            Event::Mouse(m) => matches!(m.kind, MouseEventKind::Down(_)),
            _ => false,
        };
        if let (true, Some(splash)) = (pressed, self.splash.as_mut()) {
            splash.skip();
            self.on_tick();
        }
    }

    fn set_focus(&mut self, focus: Focus) {
        match focus {
            Focus::Explorer if !self.panes.explorer_shown() => {
                self.panes.show_explorer();
                self.save_prefs();
            }
            Focus::Terminal if !self.panes.term_shown() => {
                self.panes.show_term();
                self.save_prefs();
            }
            _ => {}
        }
        if focus == Focus::Explorer && self.focus != Focus::Explorer {
            self.explorer.refresh();
        }
        self.focus = focus;
    }

    fn toggle_explorer(&mut self) {
        if self.panes.toggle_explorer() {
            self.set_focus(Focus::Explorer);
            self.status = "Archivos visibles · Ctrl+B los oculta".into();
        } else {
            if self.focus == Focus::Explorer {
                self.focus = Focus::Editor;
            }
            self.status = "Archivos ocultos · Ctrl+B los muestra".into();
        }
        self.save_prefs();
    }

    fn toggle_terminal(&mut self) {
        if self.panes.toggle_term() {
            self.set_focus(Focus::Terminal);
            self.status = "Terminal visible · Ctrl+J la oculta".into();
        } else {
            if self.focus == Focus::Terminal {
                self.focus = Focus::Editor;
            }
            self.status = "Terminal oculta · Ctrl+J la muestra".into();
        }
        self.save_prefs();
    }

    fn toggle_zen(&mut self) {
        if self.panes.toggle_zen() {
            self.focus = Focus::Editor;
            self.status = "Modo zen · Ctrl+K vuelve".into();
        } else {
            if !self.panes.explorer_shown() && self.focus == Focus::Explorer {
                self.focus = Focus::Editor;
            }
            self.status = "Modo zen desactivado".into();
        }
        self.save_prefs();
    }

    fn toggle_side(&mut self) {
        let side = self.panes.toggle_side();
        self.panes.show_term();
        self.status = format!("Terminal {}", side.label());
        self.save_prefs();
    }

    fn cycle_theme(&mut self) {
        self.theme = self.theme.next();
        self.editors.set_theme(self.theme.syntect);
        self.status = format!("Tema: {}", self.theme.name);
        self.save_prefs();
    }

    fn save_prefs(&mut self) {
        let prefs = Prefs {
            theme: self.theme.name.to_string(),
            sizes: self.panes.sizes(),
        };
        if self.store.set_ui(prefs.fields()).is_err() {
            self.status = "No se pudieron guardar las preferencias".into();
        }
    }

    fn on_paste(&mut self, text: &str) {
        if let Some(modal) = &mut self.modal {
            if let Modal::Input { text: buffer, .. } = modal {
                buffer.extend(
                    text.lines()
                        .next()
                        .unwrap_or("")
                        .chars()
                        .filter(|c| !c.is_control()),
                );
            }
            return;
        }
        if self.projects.visible() {
            self.projects.paste(text);
            return;
        }
        match self.editors.active_mut() {
            Some(editor) if self.focus == Focus::Editor => editor.insert_text(text),
            None if self.focus == Focus::Editor => {}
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
            self.status =
                "Hay cambios sin guardar: repite la acción para abrir el proyecto y descartarlos"
                    .into();
            self.open_armed = Some(path);
            return;
        }
        self.open_armed = None;
        let root = crate::shell::canonical(&path).unwrap_or(path);
        let _ = self.projects.remember(&root);
        self.enter_folder(&root);
        self.explorer = Explorer::new(root.clone()).with_icons(self.explorer.icons());
        self.editors = Editors::new(self.theme.syntect);
        self.project = Some(root);
        self.projects.hide();
        self.panes.show_explorer();
        self.focus = Focus::Explorer;
    }

    fn enter_folder(&mut self, root: &std::path::Path) {
        if self.term.busy() {
            self.status = "La terminal está ocupada: no se cambió su carpeta".into();
            return;
        }
        self.term
            .run(&crate::shell::Shell::native().cd(&root.to_string_lossy()));
    }

    fn on_about_key(&mut self, k: KeyEvent) -> Flow {
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        match k.code {
            KeyCode::F(1) | KeyCode::Esc => self.about.hide(),
            KeyCode::Char('q') if ctrl => return self.request_quit(),
            _ => {}
        }
        Flow::Continue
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
        match action {
            Action::None => {}
            Action::Open(path) => match self.editors.open(&path) {
                Ok(()) => self.focus = Focus::Editor,
                Err(reason) => {
                    let rel = path.strip_prefix(self.explorer.root()).unwrap_or(&path);
                    self.status = format!("No se abrió {}: {reason}", rel.display());
                }
            },
            Action::Ask(ask) => self.ask(ask),
        }
    }

    fn ask(&mut self, ask: Ask) {
        let modal = match ask {
            Ask::Delete(path) => Modal::Confirm(path),
            Ask::Rename(ref path) => Modal::Input {
                text: Files::name_of(path),
                ask,
            },
            Ask::FindInFile => Modal::Input {
                text: self.last_find.clone(),
                ask,
            },
            other => Modal::Input {
                ask: other,
                text: String::new(),
            },
        };
        self.modal = Some(modal);
    }

    fn prompt_text(&self) -> Option<String> {
        match self.modal.as_ref()? {
            Modal::Input { ask, text } => Some(format!("{} {text}▏", ask.label())),
            Modal::Confirm(path) => {
                Some(format!("¿Borrar {}? s = sí · n = no", Files::name_of(path)))
            }
        }
    }

    fn on_modal_key(&mut self, k: KeyEvent) {
        let Some(modal) = self.modal.take() else {
            return;
        };
        let typed = k.modifiers.contains(KeyModifiers::CONTROL)
            == k.modifiers.contains(KeyModifiers::ALT)
            || !k.modifiers.contains(KeyModifiers::CONTROL);
        match modal {
            Modal::Input { ask, mut text } => match k.code {
                KeyCode::Enter => self.commit(ask, text),
                KeyCode::Esc => self.status = "Cancelado".into(),
                KeyCode::Backspace => {
                    text.pop();
                    self.modal = Some(Modal::Input { ask, text });
                }
                KeyCode::Char(c) if typed => {
                    text.push(c);
                    self.modal = Some(Modal::Input { ask, text });
                }
                _ => self.modal = Some(Modal::Input { ask, text }),
            },
            Modal::Confirm(path) => match k.code {
                _ if !typed => self.modal = Some(Modal::Confirm(path)),
                KeyCode::Char('s' | 'S' | 'y' | 'Y') => self.delete(&path),
                KeyCode::Char('n' | 'N') | KeyCode::Esc => self.status = "Cancelado".into(),
                _ => self.modal = Some(Modal::Confirm(path)),
            },
        }
    }

    fn commit(&mut self, ask: Ask, text: String) {
        match ask {
            Ask::NewFile(dir) => match Files::create_file(&dir, &text) {
                Ok(path) => {
                    self.explorer.reveal(&path);
                    let name = Files::name_of(&path);
                    self.on_action(Action::Open(path));
                    self.status =
                        format!("Creado {name}: ya estás en el editor · F2 vuelve a archivos");
                }
                Err(e) => self.status = e,
            },
            Ask::NewDir(dir) => match Files::create_dir(&dir, &text) {
                Ok(path) => {
                    self.explorer.reveal(&path);
                    self.status = format!("Carpeta creada: {}", Files::name_of(&path));
                }
                Err(e) => self.status = e,
            },
            Ask::Rename(path) => self.rename(&path, &text),
            Ask::Search => {
                self.status = match self.explorer.find(&text) {
                    Ok(found) => format!("Coincidencia {found}"),
                    Err(e) => e,
                }
            }
            Ask::FindInFile => self.find_in_file(text),
            Ask::Delete(_) => {}
        }
    }

    fn find_in_file(&mut self, text: String) {
        let Some(editor) = self.editors.active_mut() else {
            return;
        };
        self.status = match editor.find_next(&text) {
            Some((line, count)) => {
                format!("Línea {line} · {count} coincidencias · Ctrl+F y Enter para la siguiente")
            }
            None => format!("Sin coincidencias para {text}"),
        };
        self.last_find = text;
        self.focus = Focus::Editor;
    }

    fn rename(&mut self, path: &Path, name: &str) {
        if self.editors.has_under(path) {
            self.status = "Cierra la pestaña de ese archivo antes de renombrar".into();
            return;
        }
        match Files::rename(path, name) {
            Ok(target) => {
                self.explorer.reveal(&target);
                self.status = format!("Renombrado a {}", Files::name_of(&target));
            }
            Err(e) => self.status = e,
        }
    }

    fn delete(&mut self, path: &Path) {
        if self.editors.has_under(path) {
            self.status = "Cierra las pestañas de ese archivo antes de borrar".into();
            return;
        }
        match Files::delete(path) {
            Ok(()) => {
                self.explorer.refresh();
                self.status = format!("Borrado {}", Files::name_of(path));
            }
            Err(e) => self.status = e,
        }
    }

    fn focus_editor(&mut self) {
        self.set_focus(Focus::Editor);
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
        } else if self.editors.is_empty() && self.panes.explorer_shown() {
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
            let ext = path
                .extension()
                .map(|e| format!(".{}", e.to_string_lossy()));
            self.status = format!(
                "No sé cómo ejecutar {}",
                ext.unwrap_or_else(|| editor.name().to_string())
            );
            return;
        };
        if editor.modified()
            && let Err(e) = editor.save()
        {
            self.status = format!("Error al guardar: {e}");
            return;
        }
        if self.term.busy() {
            self.status = "La terminal está ocupada con otro programa".into();
            return;
        }
        self.term.run(&command);
        if !self.panes.term_shown() {
            self.panes.show_term();
            self.save_prefs();
        }
    }

    fn copy(&mut self, cut: bool) {
        let Some(editor) = self.editors.active_mut() else {
            return;
        };
        let text = if cut {
            editor.cut_selection()
        } else {
            editor.selected_text()
        };
        if let Some(text) = text {
            self.clipboard.copy(&text);
        }
    }

    fn copy_term(&mut self) -> bool {
        let Some(text) = self.term.selection_text() else {
            return false;
        };
        self.copy_text(&text);
        true
    }

    fn copy_text(&mut self, text: &str) {
        self.status = if self.clipboard.copy(text) {
            format!("Copiado: {} caracteres", text.chars().count())
        } else {
            "No se pudo copiar al portapapeles".into()
        };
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
        let ctrl =
            k.modifiers.contains(KeyModifiers::CONTROL) && !k.modifiers.contains(KeyModifiers::ALT);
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
        if self.menu.visible() {
            return match self.menu.key(k) {
                Some(name) => self.press(key_event(name)),
                None => Flow::Continue,
            };
        }
        if self.about.visible() {
            return self.on_about_key(k);
        }
        if self.modal.is_some() {
            self.on_modal_key(k);
            return Flow::Continue;
        }
        if k.code == KeyCode::F(1) {
            self.about.toggle();
            return Flow::Continue;
        }
        if k.code == KeyCode::F(10) && self.focus != Focus::Terminal {
            self.menu.toggle();
            return Flow::Continue;
        }
        if self.projects.visible() {
            return self.on_projects_key(k);
        }
        match k.code {
            KeyCode::Char('q') if ctrl => return self.request_quit(),
            KeyCode::F(2) => self.set_focus(Focus::Explorer),
            KeyCode::F(3) => self.focus_editor(),
            KeyCode::F(4) => self.set_focus(Focus::Terminal),
            KeyCode::F(6) => self.toggle_projects(),
            KeyCode::F(8) => self.toggle_side(),
            KeyCode::F(9) => self.cycle_theme(),
            KeyCode::Char('b') if ctrl => self.toggle_explorer(),
            KeyCode::Char('j') if ctrl => self.toggle_terminal(),
            KeyCode::Char('k') if ctrl => self.toggle_zen(),
            KeyCode::Char('s') if ctrl && in_editor => self.save(),
            KeyCode::Char('f') if ctrl && in_editor && !self.editors.is_empty() => {
                self.ask(Ask::FindInFile)
            }
            KeyCode::Char('w') if ctrl && in_editor => self.close_tab(),
            KeyCode::F(7) => self.run_file(),
            KeyCode::Char('c' | 'C') if ctrl && shift => {
                if !self.copy_term() && in_editor {
                    self.copy(false);
                }
            }
            KeyCode::Char('c') if ctrl && self.focus == Focus::Terminal && self.copy_term() => {}
            KeyCode::Char('c') if ctrl && in_editor => self.copy(false),
            KeyCode::Char('x') if ctrl && in_editor => self.copy(true),
            KeyCode::Char('v') if ctrl && self.focus != Focus::Explorer => self.paste_clipboard(),
            _ if self.focus == Focus::Explorer && !self.panes.areas().explorer.is_empty() => {
                let action = self.explorer.key(k);
                self.on_action(action);
            }
            _ if self.focus == Focus::Explorer => {}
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

    fn on_mouse(&mut self, m: MouseEvent) -> Flow {
        if self.modal.is_some() {
            return Flow::Continue;
        }
        if self.menu.visible() {
            return match self.menu.mouse(m) {
                Some(name) => self.press(key_event(name)),
                None => Flow::Continue,
            };
        }
        if let Some(key) = self.button_at(m) {
            return self.press(key);
        }
        if self.about.visible() {
            if matches!(m.kind, MouseEventKind::Down(_)) {
                self.about.hide();
            }
            return Flow::Continue;
        }
        if self.projects.visible() {
            let outcome = self.projects.mouse(m);
            self.apply(outcome);
            return Flow::Continue;
        }
        match self.panes.mouse(m) {
            PaneEvent::Ignored => self.route_mouse(m),
            PaneEvent::Moved => {}
            PaneEvent::Dropped => self.save_prefs(),
        }
        Flow::Continue
    }

    fn button_at(&self, m: MouseEvent) -> Option<KeyEvent> {
        if m.kind != MouseEventKind::Down(MouseButton::Left) {
            return None;
        }
        let pos = Position::new(m.column, m.row);
        self.buttons
            .iter()
            .find(|b| b.area.contains(pos))
            .map(|b| b.key)
    }

    fn press(&mut self, key: KeyEvent) -> Flow {
        if self.about.visible() && key.code != KeyCode::F(1) {
            self.about.hide();
        }
        if key.code == KeyCode::F(10) {
            self.menu.toggle();
            return Flow::Continue;
        }
        let plain = !key.modifiers.contains(KeyModifiers::CONTROL);
        let explorer_key = matches!(key.code, KeyCode::Char(_) | KeyCode::Delete) && plain;
        if explorer_key && !self.projects.visible() {
            self.set_focus(Focus::Explorer);
        }
        self.on_key(key)
    }

    fn route_mouse(&mut self, m: MouseEvent) {
        let a = self.panes.areas();
        let pos = Position::new(m.column, m.row);
        let on_tabs = a.editor.contains(pos) && m.row == a.editor.y;
        match m.kind {
            MouseEventKind::Down(MouseButton::Left) if on_tabs => self.click_tab(m.column),
            MouseEventKind::Down(MouseButton::Left) if a.editor_inner.contains(pos) => {
                self.set_focus(Focus::Editor);
                self.editors.mouse_down(m.column, m.row);
            }
            MouseEventKind::Drag(MouseButton::Left) if self.editors.tab_dragging() => {
                self.editors.drag_tab_to(m.column)
            }
            MouseEventKind::Up(MouseButton::Left) if self.editors.tab_dragging() => {
                self.editors.drop_tab()
            }
            MouseEventKind::Drag(MouseButton::Left) if self.term.selecting() => {
                self.term.select_drag(a.term_inner, m.column, m.row);
            }
            MouseEventKind::Up(MouseButton::Left) if self.term.selecting() => {
                self.end_term_selection()
            }
            MouseEventKind::Drag(MouseButton::Left) => self.editors.mouse_drag(m.column, m.row),
            MouseEventKind::Up(MouseButton::Left) => self.editors.mouse_up(),
            MouseEventKind::Down(MouseButton::Left) if a.explorer.contains(pos) => {
                self.click_explorer(m.row)
            }
            MouseEventKind::Down(MouseButton::Left) if a.term_inner.contains(pos) => {
                self.set_focus(Focus::Terminal);
                self.term.select_start(a.term_inner, m.column, m.row);
            }
            MouseEventKind::Down(_) if a.term.contains(pos) => self.set_focus(Focus::Terminal),
            MouseEventKind::Down(MouseButton::Left) if a.editor.contains(pos) => {
                self.set_focus(Focus::Editor)
            }
            MouseEventKind::ScrollUp | MouseEventKind::ScrollDown => {
                self.scroll_at(pos, m.kind == MouseEventKind::ScrollUp)
            }
            _ => {}
        }
    }

    fn end_term_selection(&mut self) {
        if let Some(text) = self.term.select_end() {
            self.copy_text(&text);
        }
    }

    fn click_tab(&mut self, column: u16) {
        let Some(hit) = self.editors.tab_hit(column) else {
            return;
        };
        self.set_focus(Focus::Editor);
        match hit {
            TabHit::Tab(i) => {
                self.editors.activate(i);
                self.editors.start_tab_drag(i);
            }
            TabHit::Close(i) => {
                if self.editors.active_index() != i {
                    self.editors.activate(i);
                }
                self.close_tab();
            }
            TabHit::Prev | TabHit::Next => self.editors.reveal_hidden(hit),
        }
    }

    fn click_explorer(&mut self, row: u16) {
        self.set_focus(Focus::Explorer);
        let inner = self.panes.areas().explorer_inner;
        if row >= inner.y && row < inner.bottom() {
            let action = self.explorer.click(row - inner.y);
            self.on_action(action);
        }
    }

    fn scroll_at(&mut self, pos: Position, up: bool) {
        let a = self.panes.areas();
        let delta = if up { -3 } else { 3 };
        if a.explorer.contains(pos) {
            self.explorer.scroll(delta);
        } else if a.editor.contains(pos) {
            self.editors.scroll(delta);
        } else if a.term.contains(pos) && self.term.alternate() {
            let code = if up { KeyCode::Up } else { KeyCode::Down };
            for _ in 0..3 {
                self.term.key(code.into());
            }
        } else if a.term.contains(pos) {
            self.term.scroll(if up { 3 } else { -3 });
        }
    }
}
