use ratatui::style::{Color, Modifier, Style};
use ratatui::text::Line;
use ratatui::widgets::{Block, BorderType};

const fn hex(value: u32) -> Color {
    Color::Rgb((value >> 16) as u8, (value >> 8) as u8, value as u8)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Theme {
    pub name: &'static str,
    pub syntect: &'static str,
    pub main: Color,
    pub agent: Color,
    pub advisor: Color,
    pub done: Color,
    pub dim: Color,
    pub failed: Color,
    pub warn: Color,
    pub info: Color,
    pub accent: Color,
    pub text: Color,
    pub guide: Color,
    pub on_main: Color,
    pub selection: Color,
    pub current_line: Color,
    pub tab_active: Color,
    pub row_focus: Color,
    pub row_idle: Color,
    pub indent_guide: Color,
    pub indent_guide_active: Color,
    pub line_number_active: Color,
    pub match_bg: Color,
    pub block_shade: Color,
}

const ORIGINAL: Theme = Theme {
    name: "original",
    syntect: "base16-ocean.dark",
    main: hex(0xE6845D),
    agent: hex(0x7CAAE8),
    advisor: hex(0xB1A7E6),
    done: hex(0x7BE396),
    dim: hex(0x8E8E9A),
    failed: hex(0xF2605C),
    warn: hex(0xF2C14E),
    info: hex(0x5FE1EA),
    accent: hex(0xF07AC0),
    text: hex(0xD2D2D8),
    guide: hex(0x4A4A58),
    on_main: Color::Black,
    selection: hex(0x2B4568),
    current_line: hex(0x2A2D3A),
    tab_active: hex(0x3B2A22),
    row_focus: hex(0x2E3A52),
    row_idle: hex(0x262A36),
    indent_guide: hex(0x33364A),
    indent_guide_active: hex(0x6C7290),
    line_number_active: hex(0xF5F5FA),
    match_bg: hex(0x3E5578),
    block_shade: hex(0x1F2130),
};

const LIGHT: Theme = Theme {
    name: "light",
    syntect: "InspiredGitHub",
    main: hex(0xBC4C00),
    agent: hex(0x0969DA),
    advisor: hex(0x8250DF),
    done: hex(0x1A7F37),
    dim: hex(0x59636E),
    failed: hex(0xD1242F),
    warn: hex(0x9A6700),
    info: hex(0x1B7C83),
    accent: hex(0xBF3989),
    text: hex(0x1F2328),
    guide: hex(0xAEB6BF),
    on_main: Color::White,
    selection: hex(0xB6D4F2),
    current_line: hex(0xEDF0F4),
    tab_active: hex(0xFADDC8),
    row_focus: hex(0xD3E4F8),
    row_idle: hex(0xE6EAEF),
    indent_guide: hex(0xD5DBE1),
    indent_guide_active: hex(0x8C959F),
    line_number_active: hex(0x1F2328),
    match_bg: hex(0xFFDF9E),
    block_shade: hex(0xF4F6F9),
};

const RETRO: Theme = Theme {
    name: "retro",
    syntect: "base16-ocean.dark",
    main: hex(0xB8C76F),
    agent: hex(0x70A4B2),
    advisor: hex(0x8C80D6),
    done: hex(0x9AD284),
    dim: hex(0x959595),
    failed: hex(0xB08070),
    warn: hex(0xE2D86F),
    info: hex(0x7FC8C0),
    accent: hex(0xC890B8),
    text: hex(0xC8C8B8),
    guide: hex(0x4F5446),
    on_main: Color::Black,
    selection: hex(0x3C4A3A),
    current_line: hex(0x262A22),
    tab_active: hex(0x3A4030),
    row_focus: hex(0x33402F),
    row_idle: hex(0x2A2E26),
    indent_guide: hex(0x353A2E),
    indent_guide_active: hex(0x6E7A58),
    line_number_active: hex(0xE8E8D0),
    match_bg: hex(0x4C5E38),
    block_shade: hex(0x1F221B),
};

const MONO: Theme = Theme {
    name: "mono",
    syntect: "base16-ocean.dark",
    main: hex(0xF2F2F5),
    agent: hex(0xD2D2D8),
    advisor: hex(0xB8B8C0),
    done: hex(0xA3A3AC),
    dim: hex(0x8E8E9A),
    failed: hex(0xE0707A),
    warn: hex(0xE5C07B),
    info: hex(0xC4C4CC),
    accent: hex(0xAEAEB8),
    text: hex(0xD2D2D8),
    guide: hex(0x4A4A52),
    on_main: Color::Black,
    selection: hex(0x44444E),
    current_line: hex(0x2A2A30),
    tab_active: hex(0x3A3A44),
    row_focus: hex(0x3A3A44),
    row_idle: hex(0x2C2C32),
    indent_guide: hex(0x35353C),
    indent_guide_active: hex(0x70707C),
    line_number_active: hex(0xFAFAFC),
    match_bg: hex(0x52525E),
    block_shade: hex(0x222226),
};

const ALL: [Theme; 4] = [ORIGINAL, LIGHT, RETRO, MONO];

impl Theme {
    pub fn by_name(name: &str) -> Theme {
        ALL.iter()
            .copied()
            .find(|t| t.name == name)
            .unwrap_or(ORIGINAL)
    }

    pub fn next(&self) -> Theme {
        let index = ALL.iter().position(|t| t.name == self.name).unwrap_or(0);
        ALL[(index + 1) % ALL.len()]
    }

    pub fn border(&self, focused: bool) -> Style {
        Style::default().fg(if focused { self.main } else { self.guide })
    }

    /// Tecla de un botón de la barra: resaltada sobre fondo suave.
    pub fn button_key(&self) -> Style {
        Style::default()
            .fg(self.main)
            .bg(self.row_idle)
            .add_modifier(Modifier::BOLD)
    }

    /// Texto de un botón de la barra.
    pub fn button_label(&self) -> Style {
        Style::default().fg(self.text).bg(self.row_idle)
    }

    pub fn frame(&self, title: &str, focused: bool) -> Block<'static> {
        let title_style = if focused {
            Style::default().fg(self.main).add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(self.dim)
        };
        let block = Block::bordered()
            .border_type(BorderType::Rounded)
            .border_style(self.border(focused));
        if title.is_empty() {
            block
        } else {
            block.title(Line::styled(title.to_string(), title_style))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cycles_through_four_themes_and_back() {
        let mut theme = Theme::by_name("original");
        let mut seen = Vec::new();
        for _ in 0..4 {
            seen.push(theme.name);
            theme = theme.next();
        }
        assert_eq!(seen, vec!["original", "light", "retro", "mono"]);
        assert_eq!(theme.name, "original");
    }

    #[test]
    fn unknown_name_falls_back_to_original() {
        assert_eq!(Theme::by_name("nope").name, "original");
        assert_eq!(Theme::by_name("light").syntect, "InspiredGitHub");
    }
}
