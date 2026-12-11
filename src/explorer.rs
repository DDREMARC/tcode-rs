use std::collections::HashSet;
use std::path::{Path, PathBuf};

use ratatui::buffer::Buffer;
use ratatui::crossterm::event::{KeyCode, KeyEvent};
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};

use crate::theme::Theme;

const HIDDEN: &[&str] = &[
    ".git",
    "__pycache__",
    ".venv",
    "node_modules",
    ".mypy_cache",
    ".idea",
    "target",
];
const SEARCH_LIMIT: usize = 5000;

fn collect_matches(dir: &Path, query: &str, out: &mut Vec<PathBuf>) {
    let Ok(read) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<std::fs::DirEntry> = read.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        if out.len() >= SEARCH_LIMIT {
            return;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if HIDDEN.contains(&name.as_str()) {
            continue;
        }
        let path = entry.path();
        if name.to_lowercase().contains(query) {
            out.push(path.clone());
        }
        if entry.file_type().is_ok_and(|t| t.is_dir()) {
            collect_matches(&path, query, out);
        }
    }
}

struct Node {
    path: PathBuf,
    name: String,
    depth: u16,
    is_dir: bool,
    guides: String,
    last: bool,
}

impl Node {
    fn icon(&self, open: bool) -> &'static str {
        if self.is_dir {
            return if open { "\u{f07c}" } else { "\u{f07b}" };
        }
        let lower = self.name.to_lowercase();
        match lower.rsplit_once('.').map(|(_, e)| e).unwrap_or("") {
            "rs" => "\u{e7a8}",
            "java" | "jar" => "\u{e738}",
            "py" => "\u{e73c}",
            "js" | "mjs" | "cjs" => "\u{e74e}",
            "ts" | "tsx" => "\u{e628}",
            "html" | "htm" => "\u{e736}",
            "css" | "scss" => "\u{e749}",
            "php" => "\u{e73d}",
            "md" => "\u{e73e}",
            "json" => "\u{e60b}",
            "sql" | "db" => "\u{f1c0}",
            "sh" | "bash" | "zsh" | "fish" | "bat" | "ps1" => "\u{f489}",
            "toml" | "yaml" | "yml" | "ini" | "conf" | "cfg" => "\u{e615}",
            "png" | "jpg" | "jpeg" | "gif" | "svg" | "ico" => "\u{f1c5}",
            "lock" => "\u{f023}",
            _ if lower.starts_with(".git") => "\u{e702}",
            _ => "\u{f15b}",
        }
    }

    fn color(&self, theme: &Theme) -> Color {
        if self.is_dir {
            return theme.agent;
        }
        let lower = self.name.to_lowercase();
        if lower.starts_with('.') || lower.ends_with(".lock") {
            return theme.dim;
        }
        let ext = lower.rsplit_once('.').map(|(_, e)| e).unwrap_or("");
        match ext {
            "rs" | "java" | "kt" | "go" | "c" | "h" | "cpp" | "cc" | "hpp" | "cs" | "swift" => {
                theme.main
            }
            "py" | "js" | "mjs" | "cjs" | "ts" | "tsx" | "jsx" | "php" | "rb" | "lua" | "pl" => {
                theme.warn
            }
            "sh" | "bash" | "zsh" | "fish" | "ps1" | "bat" => theme.done,
            "json" | "toml" | "yaml" | "yml" | "xml" | "ini" | "cfg" | "conf" | "env" | "sql" => {
                theme.info
            }
            "md" | "txt" | "rst" | "pdf" | "png" | "jpg" | "jpeg" | "gif" | "svg" | "ico" => {
                theme.advisor
            }
            "html" | "htm" | "css" | "scss" | "vue" | "svelte" => theme.accent,
            _ => theme.text,
        }
    }
}

pub enum Action {
    None,
    Open(PathBuf),
    Ask(Ask),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Ask {
    NewFile(PathBuf),
    NewDir(PathBuf),
    Rename(PathBuf),
    Delete(PathBuf),
    Search,
    FindInFile,
}

impl Ask {
    pub fn label(&self) -> &'static str {
        match self {
            Ask::NewFile(_) => "Nuevo archivo:",
            Ask::NewDir(_) => "Nueva carpeta:",
            Ask::Rename(_) => "Renombrar a:",
            Ask::Delete(_) => "Borrar:",
            Ask::Search => "Buscar archivo:",
            Ask::FindInFile => "Buscar en el archivo:",
        }
    }
}

struct Search {
    query: String,
    hits: Vec<PathBuf>,
    at: usize,
}

pub struct Explorer {
    root: PathBuf,
    nodes: Vec<Node>,
    expanded: HashSet<PathBuf>,
    selected: usize,
    offset: usize,
    height: usize,
    search: Option<Search>,
    icons: bool,
}

impl Explorer {
    pub fn new(root: PathBuf) -> Self {
        let mut ex = Self {
            expanded: HashSet::from([root.clone()]),
            root,
            nodes: Vec::new(),
            selected: 0,
            offset: 0,
            height: 1,
            search: None,
            icons: false,
        };
        ex.refresh();
        ex
    }

    pub fn with_icons(mut self, icons: bool) -> Self {
        self.icons = icons;
        self
    }

    pub fn icons(&self) -> bool {
        self.icons
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn reveal(&mut self, target: &Path) {
        let mut dir = target.parent();
        while let Some(d) = dir.filter(|d| d.starts_with(&self.root)) {
            self.expanded.insert(d.to_path_buf());
            dir = d.parent();
        }
        self.refresh();
        if let Some(i) = self.nodes.iter().position(|n| n.path == target) {
            self.selected = i;
        }
        self.clamp();
    }

    pub fn find(&mut self, query: &str) -> Result<String, String> {
        let query = query.trim().to_lowercase();
        if query.is_empty() {
            return Err("Escribe algo para buscar".into());
        }
        let previous = self
            .search
            .take()
            .filter(|s| s.query == query && !s.hits.is_empty());
        let (hits, at) = match previous {
            Some(s) => {
                let at = (s.at + 1) % s.hits.len();
                (s.hits, at)
            }
            None => {
                let mut hits = Vec::new();
                collect_matches(&self.root, &query, &mut hits);
                if hits.is_empty() {
                    return Err(format!("Sin coincidencias para {query}"));
                }
                (hits, 0)
            }
        };
        let target = hits[at].clone();
        let total = hits.len();
        self.search = Some(Search { query, hits, at });
        self.reveal(&target);
        let shown = target
            .strip_prefix(&self.root)
            .unwrap_or(&target)
            .display()
            .to_string();
        Ok(format!("{}/{total}  {shown}", at + 1))
    }

    pub fn target_dir(&self) -> PathBuf {
        let node = &self.nodes[self.selected];
        if node.is_dir {
            node.path.clone()
        } else {
            node.path
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_else(|| self.root.clone())
        }
    }

    fn selected_ask(&self, build: fn(PathBuf) -> Ask) -> Action {
        let node = &self.nodes[self.selected];
        if node.depth == 0 {
            Action::None
        } else {
            Action::Ask(build(node.path.clone()))
        }
    }

    pub fn refresh(&mut self) {
        let keep = self.nodes.get(self.selected).map(|n| n.path.clone());
        self.nodes.clear();
        let name = self
            .root
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| self.root.display().to_string());
        self.nodes.push(Node {
            path: self.root.clone(),
            name,
            depth: 0,
            is_dir: true,
            guides: String::new(),
            last: true,
        });
        let root = self.root.clone();
        self.walk(&root, 1, String::new());
        self.expanded.retain(|p| p.is_dir());
        self.selected = keep
            .and_then(|k| self.nodes.iter().position(|n| n.path == k))
            .unwrap_or(self.selected.min(self.nodes.len() - 1));
        self.clamp();
    }

    fn walk(&mut self, dir: &Path, depth: u16, guides: String) {
        if !self.expanded.contains(dir) {
            return;
        }
        let Ok(read) = std::fs::read_dir(dir) else {
            return;
        };
        let mut entries: Vec<(bool, String, PathBuf)> = read
            .flatten()
            .filter_map(|e| {
                let name = e.file_name().to_string_lossy().into_owned();
                if HIDDEN.contains(&name.as_str()) {
                    return None;
                }
                let path = e.path();
                Some((path.is_dir(), name, path))
            })
            .collect();
        entries.sort_by(|a, b| {
            b.0.cmp(&a.0)
                .then_with(|| a.1.to_lowercase().cmp(&b.1.to_lowercase()))
        });
        let count = entries.len();
        for (i, (is_dir, name, path)) in entries.into_iter().enumerate() {
            let last = i + 1 == count;
            self.nodes.push(Node {
                path: path.clone(),
                name,
                depth,
                is_dir,
                guides: guides.clone(),
                last,
            });
            if is_dir {
                let child = format!("{guides}{}", if last { "   " } else { "│  " });
                self.walk(&path, depth + 1, child);
            }
        }
    }

    fn clamp(&mut self) {
        let h = self.height.max(1);
        if self.selected < self.offset {
            self.offset = self.selected;
        } else if self.selected >= self.offset + h {
            self.offset = self.selected + 1 - h;
        }
        let max_off = self.nodes.len().saturating_sub(h);
        self.offset = self.offset.min(max_off);
    }

    fn select(&mut self, i: isize) {
        let last = self.nodes.len() as isize - 1;
        self.selected = i.clamp(0, last.max(0)) as usize;
        self.clamp();
    }

    fn toggle(&mut self, i: usize, open: Option<bool>) {
        let node = &self.nodes[i];
        if !node.is_dir || (node.depth == 0 && open != Some(true)) {
            return;
        }
        let path = node.path.clone();
        let is_open = self.expanded.contains(&path);
        match open.unwrap_or(!is_open) {
            true => self.expanded.insert(path),
            false => self.expanded.remove(&path),
        };
        self.refresh();
    }

    fn activate(&mut self, i: usize) -> Action {
        if self.nodes[i].is_dir {
            self.toggle(i, None);
            Action::None
        } else {
            Action::Open(self.nodes[i].path.clone())
        }
    }

    fn parent_index(&self, i: usize) -> Option<usize> {
        let d = self.nodes[i].depth;
        (0..i).rev().find(|&j| self.nodes[j].depth + 1 == d)
    }

    pub fn key(&mut self, k: KeyEvent) -> Action {
        let s = self.selected as isize;
        let page = self.height.max(1) as isize;
        match k.code {
            KeyCode::Up | KeyCode::Char('k') => self.select(s - 1),
            KeyCode::Down | KeyCode::Char('j') => self.select(s + 1),
            KeyCode::PageUp => self.select(s - page),
            KeyCode::PageDown => self.select(s + page),
            KeyCode::Home => self.select(0),
            KeyCode::End => self.select(isize::MAX / 2),
            KeyCode::Char('r') => self.refresh(),
            KeyCode::Char('n') => return Action::Ask(Ask::NewFile(self.target_dir())),
            KeyCode::Char('N') => return Action::Ask(Ask::NewDir(self.target_dir())),
            KeyCode::Char('R') => return self.selected_ask(Ask::Rename),
            KeyCode::Delete => return self.selected_ask(Ask::Delete),
            KeyCode::Char('/') => return Action::Ask(Ask::Search),
            KeyCode::Right | KeyCode::Char('l') => {
                let n = &self.nodes[self.selected];
                if n.is_dir && self.expanded.contains(&n.path) {
                    self.select(s + 1);
                } else {
                    self.toggle(self.selected, Some(true));
                }
            }
            KeyCode::Left | KeyCode::Char('h') => {
                let n = &self.nodes[self.selected];
                if n.is_dir && n.depth > 0 && self.expanded.contains(&n.path) {
                    self.toggle(self.selected, Some(false));
                } else if let Some(p) = self.parent_index(self.selected) {
                    self.select(p as isize);
                }
            }
            KeyCode::Enter | KeyCode::Char(' ') => return self.activate(self.selected),
            _ => {}
        }
        Action::None
    }

    pub fn click(&mut self, row: u16) -> Action {
        let i = self.offset + row as usize;
        if i >= self.nodes.len() {
            return Action::None;
        }
        self.selected = i;
        self.activate(i)
    }

    pub fn scroll(&mut self, delta: isize) {
        let max_off = self.nodes.len().saturating_sub(self.height.max(1)) as isize;
        self.offset = (self.offset as isize + delta).clamp(0, max_off) as usize;
    }

    pub fn render(&mut self, area: Rect, buf: &mut Buffer, focused: bool, theme: &Theme) {
        if self.height != area.height as usize {
            self.height = area.height as usize;
            self.clamp();
        }
        let right = area.x + area.width;
        for (row, node) in self
            .nodes
            .iter()
            .enumerate()
            .skip(self.offset)
            .take(area.height as usize)
        {
            let y = area.y + (row - self.offset) as u16;
            let selected = row == self.selected;
            let bg = match (selected, focused) {
                (true, true) => Some(theme.row_focus),
                (true, false) => Some(theme.row_idle),
                _ => None,
            };
            let row_style = bg.map_or(Style::default(), |c| Style::default().bg(c));
            buf.set_style(Rect::new(area.x, y, area.width, 1), row_style);
            let marker = if selected && focused { "▌" } else { " " };
            let mut x = buf
                .set_stringn(
                    area.x,
                    y,
                    marker,
                    area.width as usize,
                    row_style.fg(theme.main),
                )
                .0;
            let open = self.expanded.contains(&node.path);
            let mut name_style = row_style.fg(node.color(theme));
            if node.depth == 0 {
                name_style = row_style.fg(theme.main).add_modifier(Modifier::BOLD);
            } else if node.is_dir && open {
                name_style = name_style.add_modifier(Modifier::BOLD);
            }
            if selected && focused {
                name_style = name_style.add_modifier(Modifier::BOLD);
            }
            let mut pieces: Vec<(String, Style)> = Vec::new();
            if node.depth > 0 {
                let branch = if node.last { "└─ " } else { "├─ " };
                pieces.push((
                    format!("{}{branch}", node.guides),
                    row_style.fg(theme.guide),
                ));
            }
            if node.is_dir {
                let arrow = if open { "▾ " } else { "▸ " };
                let color = if node.depth == 0 {
                    theme.main
                } else {
                    theme.agent
                };
                pieces.push((arrow.to_string(), row_style.fg(color)));
            }
            if self.icons {
                pieces.push((
                    format!("{} ", node.icon(open)),
                    row_style.fg(node.color(theme)),
                ));
            }
            pieces.push((node.name.clone(), name_style));
            for (text, style) in pieces {
                if x >= right {
                    break;
                }
                x = buf.set_stringn(x, y, text, (right - x) as usize, style).0;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn find_expands_folders_and_cycles_matches() {
        let root = std::env::temp_dir().join(format!("tcode-find-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("a/b")).unwrap();
        std::fs::write(root.join("a/b/clave.txt"), "").unwrap();
        std::fs::write(root.join("a/clave2.md"), "").unwrap();
        let mut ex = Explorer::new(root.clone());
        assert!(ex.find("CLAVE").unwrap().starts_with("1/2"));
        assert_eq!(ex.nodes[ex.selected].name, "clave.txt");
        assert!(ex.find("clave").unwrap().starts_with("2/2"));
        assert_eq!(ex.nodes[ex.selected].name, "clave2.md");
        assert!(ex.find("clave").unwrap().starts_with("1/2"));
        assert!(ex.find("nada").is_err());
        let _ = std::fs::remove_dir_all(&root);
    }
}
