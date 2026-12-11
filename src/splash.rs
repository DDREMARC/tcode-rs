use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use ratatui::buffer::Buffer;
use ratatui::layout::{Alignment, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Widget};

use crate::Msg;
use crate::theme::Theme;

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

const ART: &str = "\
████████╗       ██████╗ ██████╗ ██████╗ ███████╗
╚══██╔══╝      ██╔════╝██╔═══██╗██╔══██╗██╔════╝
   ██║   █████╗██║     ██║   ██║██║  ██║█████╗
   ██║   ╚════╝██║     ██║   ██║██║  ██║██╔══╝
   ██║         ╚██████╗╚██████╔╝██████╔╝███████╗
   ╚═╝          ╚═════╝ ╚═════╝ ╚═════╝ ╚══════╝";
const COLORS: [u32; 6] = [0xFFB86B, 0xFFA357, 0xF78F4A, 0xE6845D, 0xD96C3B, 0xB8552E];
const LOGO_FILE: &str = "logo.txt";

static CUSTOM: OnceLock<Logo> = OnceLock::new();

pub struct Logo {
    art: Vec<String>,
    colors: Vec<Color>,
}

impl Logo {
    fn builtin() -> Self {
        Self {
            art: ART.lines().map(str::to_string).collect(),
            colors: COLORS.iter().map(|v| Color::from_u32(*v)).collect(),
        }
    }

    fn parse(text: &str) -> Self {
        let mut logo = Self::builtin();
        let mut art = Vec::new();
        for line in text.lines() {
            match line.strip_prefix("colors:") {
                Some(list) => {
                    let colors: Vec<Color> =
                        list.split_whitespace().filter_map(Self::color).collect();
                    if !colors.is_empty() {
                        logo.colors = colors;
                    }
                }
                None => art.push(line.trim_end().to_string()),
            }
        }
        while art.last().is_some_and(String::is_empty) {
            art.pop();
        }
        if !art.is_empty() {
            logo.art = art;
        }
        logo
    }

    fn color(text: &str) -> Option<Color> {
        let hex = text.strip_prefix('#').filter(|h| h.len() == 6)?;
        u32::from_str_radix(hex, 16).ok().map(Color::from_u32)
    }

    fn template() -> String {
        let colors: Vec<String> = COLORS.iter().map(|c| format!("#{c:06X}")).collect();
        format!("colors: {}\n{ART}\n", colors.join(" "))
    }

    pub fn init(dir: &Path) {
        let path = dir.join(LOGO_FILE);
        if !path.exists() {
            let _ = std::fs::create_dir_all(dir);
            let _ = std::fs::write(&path, Self::template());
        }
        if let Ok(text) = std::fs::read_to_string(&path) {
            let _ = CUSTOM.set(Self::parse(&text));
        }
    }

    fn current() -> &'static Logo {
        CUSTOM.get_or_init(Logo::builtin)
    }

    fn painted(&self) -> Vec<Line<'static>> {
        let width = self
            .art
            .iter()
            .map(|l| Line::raw(l.as_str()).width())
            .max()
            .unwrap_or(0);
        self.art
            .iter()
            .enumerate()
            .map(|(row, text)| {
                let color = self.colors[row * self.colors.len() / self.art.len()];
                let pad = width - Line::raw(text.as_str()).width();
                Line::styled(
                    format!("{text}{}", " ".repeat(pad)),
                    Style::default().fg(color).add_modifier(Modifier::BOLD),
                )
            })
            .collect()
    }

    pub fn lines(area: Rect, spare: u16) -> Vec<Line<'static>> {
        let logo = Self::current();
        let full = logo.painted();
        let fits = full.iter().all(|l| l.width() <= area.width as usize)
            && full.len() as u16 + spare <= area.height;
        if fits {
            return full;
        }
        let style = Style::default()
            .fg(logo.colors[logo.colors.len() / 2])
            .add_modifier(Modifier::BOLD);
        vec![Line::styled("T-CODE", style)]
    }

    pub fn credits(theme: &Theme) -> Vec<Line<'static>> {
        let dim = Style::default().fg(theme.dim);
        let name = Style::default().fg(theme.main).add_modifier(Modifier::BOLD);
        vec![
            Line::from(vec![
                Span::styled("Creado por ", dim),
                Span::styled(CREATOR, name),
            ]),
            Line::from(vec![
                Span::styled("con ", dim),
                Span::styled(ASSISTANT, name),
            ]),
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
        Self {
            started: Instant::now(),
            loaded: false,
            skipped: false,
            stop: Arc::new(AtomicBool::new(false)),
        }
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
        if self.loaded {
            ratio
        } else {
            ratio.min(CAP_UNLOADED)
        }
    }

    fn bar(&self, theme: &Theme, elapsed: Duration) -> Line<'static> {
        let filled = (self.progress_at(elapsed) * BAR_WIDTH as f64).round() as usize;
        Line::from(vec![
            Span::styled("━".repeat(filled), Style::default().fg(theme.main)),
            Span::styled(
                "━".repeat(BAR_WIDTH - filled),
                Style::default().fg(theme.guide),
            ),
        ])
    }

    fn spinner(&self, theme: &Theme, elapsed: Duration) -> Line<'static> {
        let frame = (elapsed.as_millis() / TICK.as_millis()) as usize % SPINNER.len();
        Line::styled(
            format!("{} cargando…", SPINNER[frame]),
            Style::default().fg(theme.dim),
        )
    }

    fn content(&self, area: Rect, theme: &Theme) -> Vec<Line<'static>> {
        let elapsed = self.started.elapsed();
        let mut lines = Logo::lines(area, 11);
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
        let lines = self.content(area, theme);
        let height = (lines.len() as u16).min(area.height);
        let top = area.y + (area.height - height) / 2;
        let rect = Rect::new(area.x, top, area.width, height);
        Paragraph::new(lines)
            .alignment(Alignment::Center)
            .render(rect, buf);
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
        let widths: Vec<usize> = Logo::builtin().painted().iter().map(Line::width).collect();
        assert_eq!(widths.len(), 6);
        assert!(widths.iter().all(|w| *w == widths[0]));
    }

    #[test]
    fn logo_file_changes_art_and_colors() {
        let logo = Logo::parse("colors: #FF0000 mal\nAB\nCD\n\n");
        assert_eq!(logo.art, ["AB", "CD"]);
        assert_eq!(logo.colors, [Color::Rgb(255, 0, 0)]);
        assert_eq!(Logo::parse("").art.len(), 6);
    }
}
