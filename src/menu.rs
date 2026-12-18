use ratatui::buffer::Buffer;
use ratatui::crossterm::event::{KeyCode, KeyEvent, MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::{Position, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Widget};

use crate::theme::Theme;

const ITEMS: [(&str, &str); 12] = [
    ("F2", "archivos"),
    ("F3", "editor"),
    ("F4", "terminal"),
    ("F7", "ejecutar archivo"),
    ("F8", "mover terminal"),
    ("F9", "cambiar tema"),
    ("Ctrl+S", "guardar"),
    ("Ctrl+B", "ver/ocultar archivos"),
    ("Ctrl+J", "ver/ocultar terminal"),
    ("Ctrl+K", "modo zen"),
    ("F6", "proyectos"),
    ("F1", "ayuda"),
];

const KEY_COLUMN: usize = 6;
const PADDING: u16 = 4;
const BORDER: u16 = 2;

pub struct Menu {
    visible: bool,
    selected: usize,
    offset: usize,
    rows: Rect,
}

impl Menu {
    pub fn new() -> Self {
        Self {
            visible: false,
            selected: 0,
            offset: 0,
            rows: Rect::default(),
        }
    }

    pub fn visible(&self) -> bool {
        self.visible
    }

    pub fn toggle(&mut self) {
        self.visible = !self.visible;
        self.selected = 0;
        self.offset = 0;
    }

    fn close(&mut self) {
        self.visible = false;
    }

    fn width() -> u16 {
        let label = ITEMS
            .iter()
            .map(|(_, label)| label.chars().count())
            .max()
            .unwrap_or(0);
        (KEY_COLUMN + label) as u16 + PADDING + BORDER
    }

    pub fn area(body: Rect) -> Rect {
        let width = Self::width().min(body.width);
        let height = (ITEMS.len() as u16 + BORDER).min(body.height);
        Rect::new(body.right() - width, body.y, width, height)
    }

    fn keep_visible(&mut self) {
        let height = usize::from(self.rows.height).max(1);
        if self.selected < self.offset {
            self.offset = self.selected;
        } else if self.selected >= self.offset + height {
            self.offset = self.selected + 1 - height;
        }
    }

    fn step(&mut self, down: bool) {
        self.selected = if down {
            (self.selected + 1).min(ITEMS.len() - 1)
        } else {
            self.selected.saturating_sub(1)
        };
        self.keep_visible();
    }

    fn pick(&mut self, index: usize) -> Option<&'static str> {
        self.close();
        ITEMS.get(index).map(|(key, _)| *key)
    }

    pub fn key(&mut self, k: KeyEvent) -> Option<&'static str> {
        match k.code {
            KeyCode::Up => self.step(false),
            KeyCode::Down => self.step(true),
            KeyCode::Enter => return self.pick(self.selected),
            KeyCode::Esc | KeyCode::F(10) => self.close(),
            _ => {}
        }
        None
    }

    pub fn mouse(&mut self, m: MouseEvent) -> Option<&'static str> {
        let pos = Position::new(m.column, m.row);
        match m.kind {
            MouseEventKind::Down(MouseButton::Left) if self.rows.contains(pos) => {
                return self.pick(self.offset + usize::from(m.row - self.rows.y));
            }
            MouseEventKind::Down(_) => self.close(),
            MouseEventKind::ScrollUp => self.step(false),
            MouseEventKind::ScrollDown => self.step(true),
            _ => {}
        }
        None
    }

    pub fn render(&mut self, body: Rect, buf: &mut Buffer, theme: &Theme) {
        let rect = Self::area(body);
        Clear.render(rect, buf);
        let block = theme.frame(" Menú ", true);
        self.rows = block.inner(rect);
        block.render(rect, buf);
        self.keep_visible();
        let height = usize::from(self.rows.height);
        for (row, (index, (key, label))) in ITEMS
            .iter()
            .enumerate()
            .skip(self.offset)
            .take(height)
            .enumerate()
        {
            let (key_style, label_style) = if index == self.selected {
                let style = Style::default().fg(theme.on_main).bg(theme.main);
                (style.add_modifier(Modifier::BOLD), style)
            } else {
                (
                    Style::default().fg(theme.main).add_modifier(Modifier::BOLD),
                    Style::default().fg(theme.text),
                )
            };
            let width = usize::from(self.rows.width);
            let text = format!(" {label}");
            let fill = width.saturating_sub(KEY_COLUMN + 1 + text.chars().count());
            let line = Line::from(vec![
                Span::styled(format!(" {key:<KEY_COLUMN$}"), key_style),
                Span::styled(format!("{text}{}", " ".repeat(fill)), label_style),
            ]);
            let area = Rect::new(self.rows.x, self.rows.y + row as u16, self.rows.width, 1);
            line.render(area, buf);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::Theme;
    use ratatui::crossterm::event::KeyModifiers;

    fn tap(column: u16, row: u16) -> MouseEvent {
        MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column,
            row,
            modifiers: KeyModifiers::NONE,
        }
    }

    fn opened(body: Rect) -> Menu {
        let mut menu = Menu::new();
        menu.toggle();
        let mut buf = Buffer::empty(body);
        menu.render(body, &mut buf, &Theme::by_name("original"));
        menu
    }

    #[test]
    fn fits_a_phone_screen() {
        let body = Rect::new(0, 1, 50, 10);
        let area = Menu::area(body);
        assert_eq!(area.right(), body.right());
        assert!(area.width <= 50 && area.height == 10);
    }

    #[test]
    fn tapping_a_row_returns_its_key_and_closes() {
        let body = Rect::new(0, 1, 60, 20);
        let mut menu = opened(body);
        let rows = menu.rows;
        assert_eq!(menu.mouse(tap(rows.x + 2, rows.y + 3)), Some("F7"));
        assert!(!menu.visible());
    }

    #[test]
    fn tapping_outside_closes_without_action() {
        let body = Rect::new(0, 1, 60, 20);
        let mut menu = opened(body);
        assert_eq!(menu.mouse(tap(0, 5)), None);
        assert!(!menu.visible());
    }

    #[test]
    fn keyboard_scrolls_a_short_menu() {
        let body = Rect::new(0, 1, 60, 6);
        let mut menu = opened(body);
        for _ in 0..8 {
            menu.key(KeyCode::Down.into());
        }
        let mut buf = Buffer::empty(body);
        menu.render(body, &mut buf, &Theme::by_name("original"));
        assert_eq!(menu.offset, 5);
        let rows = menu.rows;
        assert_eq!(menu.mouse(tap(rows.x, rows.y + 3)), Some("Ctrl+J"));
        menu.toggle();
        assert_eq!(menu.key(KeyCode::Enter.into()), Some("F2"));
    }
}
