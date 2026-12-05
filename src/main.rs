mod app;
mod clipboard;
mod editor;
mod explorer;
mod runner;
mod term;

use std::path::PathBuf;

use anyhow::{bail, Result};
use ratatui::crossterm::event::{
    DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture, Event,
};
use ratatui::crossterm::execute;

pub enum Msg {
    Pty(Vec<u8>),
    Input(Event),
    Exit,
}

fn root_from_args() -> Result<PathBuf> {
    let arg = std::env::args_os().nth(1).map(PathBuf::from);
    let path = match arg {
        Some(p) => p,
        None => std::env::current_dir()?,
    };
    let Ok(path) = path.canonicalize() else { bail!("tcode: no existe {}", path.display()) };
    Ok(if path.is_file() { path.parent().unwrap_or(&path).to_path_buf() } else { path })
}

fn main() -> Result<()> {
    let root = root_from_args()?;
    let mut terminal = ratatui::init();
    execute!(std::io::stdout(), EnableBracketedPaste, EnableMouseCapture)?;
    let result = app::App::new(&terminal, root).and_then(|mut app| app.run(&mut terminal));
    let _ = execute!(std::io::stdout(), DisableMouseCapture, DisableBracketedPaste);
    ratatui::restore();
    result
}
