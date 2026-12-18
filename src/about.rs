use ratatui::buffer::Buffer;
use ratatui::layout::{Alignment, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph, Widget};

use crate::splash::Logo;
use crate::theme::Theme;

const KEYS: [(&str, &str); 16] = [
    ("F1", "ayuda"),
    ("F2", "ir a archivos"),
    ("F3", "ir al editor"),
    ("F4", "ir a la terminal"),
    ("F6", "proyectos"),
    ("F7", "ejecutar archivo"),
    ("F8", "terminal abajo/derecha"),
    ("F9", "cambiar tema"),
    ("F10", "menú táctil"),
    ("Ctrl+B", "mostrar/ocultar archivos"),
    ("Ctrl+J", "mostrar/ocultar terminal"),
    ("Ctrl+K", "modo zen: solo el editor"),
    ("Ctrl+S", "guardar"),
    ("Ctrl+F", "buscar en el archivo"),
    ("Ctrl+W", "cerrar pestaña"),
    ("Ctrl+Q", "salir"),
];

const KEY_COLUMN: usize = 8;
const MAX_WIDTH: u16 = 56;

pub struct About {
    visible: bool,
}

impl About {
    pub fn new() -> Self {
        Self { visible: false }
    }

    pub fn visible(&self) -> bool {
        self.visible
    }

    pub fn toggle(&mut self) {
        self.visible = !self.visible;
    }

    pub fn hide(&mut self) {
        self.visible = false;
    }

    fn key_lines(theme: &Theme) -> Vec<Line<'static>> {
        KEYS.iter()
            .map(|(key, label)| {
                Line::from(vec![
                    Span::styled(
                        format!("{key:>KEY_COLUMN$}"),
                        Style::default().fg(theme.main).add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(format!("  {label}"), Style::default().fg(theme.text)),
                ])
            })
            .collect()
    }

    fn content(area: Rect, theme: &Theme) -> Vec<Line<'static>> {
        let mut lines = Logo::lines(area, 21);
        lines.push(Line::raw(""));
        lines.push(Logo::tagline(theme));
        lines.push(Logo::version(theme));
        lines.push(Line::raw(""));
        lines.extend(Logo::credits(theme));
        lines.push(Line::raw(""));
        lines
    }

    pub fn render(&self, area: Rect, buf: &mut Buffer, theme: &Theme) {
        Clear.render(area, buf);
        let room = Rect::new(
            0,
            0,
            MAX_WIDTH.min(area.width).saturating_sub(2),
            area.height,
        );
        let head = Self::content(room, theme);
        let keys = Self::key_lines(theme);
        let height = ((head.len() + keys.len()) as u16 + 2).min(area.height);
        let width = MAX_WIDTH.min(area.width);
        let rect = Rect::new(
            area.x + (area.width - width) / 2,
            area.y + (area.height - height) / 2,
            width,
            height,
        );
        Clear.render(rect, buf);
        let block = theme.frame(" Acerca de · Esc cierra ", true);
        let inner = block.inner(rect);
        block.render(rect, buf);
        let head_height = head.len() as u16;
        Paragraph::new(head)
            .alignment(Alignment::Center)
            .render(inner, buf);
        let keys_area = Rect::new(
            inner.x,
            inner.y + head_height.min(inner.height),
            inner.width,
            inner.height.saturating_sub(head_height),
        );
        let pad = keys_area.width.saturating_sub(34) / 2;
        let padded = Rect::new(
            keys_area.x + pad,
            keys_area.y,
            keys_area.width - pad,
            keys_area.height,
        );
        Paragraph::new(keys).render(padded, buf);
    }
}

pub struct Welcome;

impl Welcome {
    pub fn render(area: Rect, buf: &mut Buffer, theme: &Theme) {
        let dim = Style::default().fg(theme.dim);
        let mut lines = Logo::lines(area, 4);
        lines.push(Line::raw(""));
        lines.push(Line::styled("F2 explorador · Enter abre un archivo", dim));
        lines.push(Line::styled("F6 proyectos · F7 ejecutar · F9 tema", dim));
        lines.push(Line::styled(
            "Ctrl+B archivos · Ctrl+J terminal · Ctrl+K zen",
            dim,
        ));
        let height = (lines.len() as u16).min(area.height);
        let top = area.y + (area.height - height) / 2;
        Paragraph::new(lines)
            .alignment(Alignment::Center)
            .render(Rect::new(area.x, top, area.width, height), buf);
    }
}
