mod about;
mod app;
mod clipboard;
mod editor;
mod explorer;
mod files;
mod image_view;
mod layout;
mod menu;
mod prefs;
mod projects;
mod runner;
mod shell;
mod splash;
mod tabs;
mod term;
mod theme;

use std::path::PathBuf;

use anyhow::{Result, bail};
use ratatui::crossterm::event::{
    DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture, Event,
};
use ratatui::crossterm::execute;

pub enum Msg {
    Pty(Vec<u8>),
    Input(Event),
    Exit,
    Tick,
    Loaded,
    Account(Option<String>),
    Repos(Result<Vec<projects::Repo>, String>),
}

fn root_from_args() -> Result<Option<PathBuf>> {
    let Some(path) = std::env::args_os().nth(1).map(PathBuf::from) else {
        return Ok(None);
    };
    let Ok(path) = shell::canonical(&path) else {
        bail!("tcode: no existe {}", path.display())
    };
    Ok(Some(if path.is_file() {
        path.parent().unwrap_or(&path).to_path_buf()
    } else {
        path
    }))
}

fn main() -> Result<()> {
    let root = root_from_args()?;
    let mut terminal = ratatui::init();
    execute!(std::io::stdout(), EnableBracketedPaste, EnableMouseCapture)?;
    let result = app::App::new(&terminal, root).and_then(|mut app| app.run(&mut terminal));
    let _ = execute!(
        std::io::stdout(),
        DisableMouseCapture,
        DisableBracketedPaste
    );
    ratatui::restore();
    result
}
