use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::Arc;
use std::time::{Duration, Instant};

use ratatui::buffer::Buffer;
use ratatui::layout::{Alignment, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Widget};

use crate::theme::Theme;
use crate::Msg;

pub const CREATOR: &str = "DDREMARC";
pub const ASSISTANT: &str = "Claude (Anthropic)";
pub const TAGLINE: &str = "editor de código para la terminal";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

const MIN_SHOWN: Duration = Duration::from_millis(900);
const MAX_SHOWN: Duration = Duration::from_millis(3000);
const TICK: Duration = Duration::from_millis(80);
const BAR_WIDTH: usize = 32;
const CAP_UNLOADED: f64 = 0.95;
const SPINNER: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

const GLYPHS: [[&str; 5]; 5] = [
    ["█████", "  █  ", "  █  ", "  █  ", "  █  "],
    [" ████", "█    ", "█    ", "█    ", " ████"],
    ["     ", " ███ ", "█   █", "█   █", " ███ "],
    ["    █", " ████", "█   █", "█   █", " ████"],
    ["     ", " ███ ", "█████", "█    ", " ████"],
];

pub struct Logo;

impl Logo {
    pub fn lines(theme: &Theme) -> Vec<Line<'static>> {
        let colors = [theme.main, theme.agent, theme.advisor, theme.done, theme.main];
        (0..5)
            .map(|row| {
                let mut spans = Vec::new();
                for (i, glyph) in GLYPHS.iter().enumerate() {
                    if i > 0 {
                        spans.push(Span::raw(" "));
                    }
                    let style = Style::default().fg(colors[i]).add_modifier(Modifier::BOLD);
                    spans.push(Span::styled(glyph[row], style));
                }
                Line::from(spans)
            })
            .collect()
    }

    pub fn credits(theme: &Theme) -> Vec<Line<'static>> {
        let dim = Style::default().fg(theme.dim);
        let name = Style::default().fg(theme.main).add_modifier(Modifier::BOLD);
        vec![
            Line::from(vec![Span::styled("Creado por ", dim), Span::styled(CREATOR, name)]),
            Line::from(vec![Span::styled("con ", dim), Span::styled(ASSISTANT, name)]),
        ]
    }

    pub fn version(theme: &Theme) -> Line<'static> {
        Line::styled(format!("v{VERSION}"), Style::default().fg(theme.dim))
    }

    pub fn tagline(theme: &Theme) -> Line<'static> {
        Line::styled(TAGLINE, Style::default().fg(theme.text))
    }
}

pub struct Splash {
    started: Instant,
    loaded: bool,
    skipped: bool,
    stop: Arc<AtomicBool>,
}

impl Splash {
    pub fn new() -> Self {
        Self { started: Instant::now(), loaded: false, skipped: false, stop: Arc::new(AtomicBool::new(false)) }
    }

    pub fn start(tx: Sender<Msg>) -> Self {
        let splash = Self::new();
        let stop = splash.stop.clone();
        std::thread::spawn(move || {
            loop {
                std::thread::sleep(TICK);
                if stop.load(Ordering::Relaxed) || tx.send(Msg::Tick).is_err() {
                    break;
                }
            }
        });
        splash
    }

    pub fn mark_loaded(&mut self) {
        self.loaded = true;
    }

    pub fn skip(&mut self) {
        self.skipped = true;
    }

    pub fn done(&self) -> bool {
        self.done_at(self.started.elapsed())
    }

    fn done_at(&self, elapsed: Duration) -> bool {
        self.skipped || elapsed >= MAX_SHOWN || (self.loaded && elapsed >= MIN_SHOWN)
    }

    fn progress_at(&self, elapsed: Duration) -> f64 {
        let ratio = (elapsed.as_secs_f64() / MIN_SHOWN.as_secs_f64()).min(1.0);
        if self.loaded { ratio } else { ratio.min(CAP_UNLOADED) }
    }

    fn bar(&self, theme: &Theme, elapsed: Duration) -> Line<'static> {
        let filled = (self.progress_at(elapsed) * BAR_WIDTH as f64).round() as usize;
        Line::from(vec![
            Span::styled("━".repeat(filled), Style::default().fg(theme.main)),
            Span::styled("━".repeat(BAR_WIDTH - filled), Style::default().fg(theme.guide)),
        ])
    }

    fn spinner(&self, theme: &Theme, elapsed: Duration) -> Line<'static> {
        let frame = (elapsed.as_millis() / TICK.as_millis()) as usize % SPINNER.len();
        Line::styled(format!("{} cargando…", SPINNER[frame]), Style::default().fg(theme.dim))
    }

    fn content(&self, theme: &Theme) -> Vec<Line<'static>> {
        let elapsed = self.started.elapsed();
        let mut lines = Logo::lines(theme);
        lines.push(Line::raw(""));
        lines.push(Logo::tagline(theme));
        lines.push(Line::raw(""));
        lines.push(self.bar(theme, elapsed));
        lines.push(self.spinner(theme, elapsed));
        lines.push(Line::raw(""));
        lines.push(Logo::version(theme));
        lines.push(Line::raw(""));
        lines.extend(Logo::credits(theme));
        lines
    }

    pub fn render(&self, area: Rect, buf: &mut Buffer, theme: &Theme) {
        let lines = self.content(theme);
        let height = (lines.len() as u16).min(area.height);
        let top = area.y + (area.height - height) / 2;
        let rect = Rect::new(area.x, top, area.width, height);
        Paragraph::new(lines).alignment(Alignment::Center).render(rect, buf);
    }
}

impl Drop for Splash {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn waits_for_loading_and_minimum_time() {
        let mut splash = Splash::new();
        assert!(!splash.done_at(ms(1000)));
        splash.mark_loaded();
        assert!(!splash.done_at(ms(400)));
        assert!(splash.done_at(ms(900)));
    }

    #[test]
    fn is_capped_at_three_seconds() {
        let splash = Splash::new();
        assert!(!splash.done_at(ms(2900)));
        assert!(splash.done_at(ms(3000)));
    }

    #[test]
    fn skip_ends_immediately() {
        let mut splash = Splash::new();
        splash.skip();
        assert!(splash.done_at(ms(0)));
    }

    #[test]
    fn progress_holds_back_until_loaded() {
        let mut splash = Splash::new();
        assert!(splash.progress_at(ms(2000)) < 1.0);
        splash.mark_loaded();
        assert_eq!(splash.progress_at(ms(2000)), 1.0);
    }

    #[test]
    fn logo_rows_have_equal_width() {
        let theme = Theme::by_name("original");
        let widths: Vec<usize> = Logo::lines(&theme).iter().map(Line::width).collect();
        assert_eq!(widths.len(), 5);
        assert!(widths.iter().all(|w| *w == widths[0]));
    }
}
