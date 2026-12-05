use std::collections::HashSet;
use std::path::{Path, PathBuf};

use ratatui::buffer::Buffer;
use ratatui::crossterm::event::{KeyCode, KeyEvent};
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};

const HIDDEN: &[&str] = &[
    ".git", "__pycache__", ".venv", "node_modules", ".mypy_cache", ".idea", "target",
];

const ORANGE: Color = Color::Rgb(0xE6, 0x84, 0x5D);
const BLUE: Color = Color::Rgb(0x7C, 0xAA, 0xE8);
const LAVENDER: Color = Color::Rgb(0xB1, 0xA7, 0xE6);
const GREEN: Color = Color::Rgb(0x7B, 0xE3, 0x96);
const GOLD: Color = Color::Rgb(0xF2, 0xC1, 0x4E);
const CYAN: Color = Color::Rgb(0x5F, 0xE1, 0xEA);
const MAGENTA: Color = Color::Rgb(0xF0, 0x7A, 0xC0);
const DIM: Color = Color::Rgb(0x8E, 0x8E, 0x9A);
const TEXT: Color = Color::Rgb(0xD2, 0xD2, 0xD8);
const GUIDE: Color = Color::Rgb(0x4A, 0x4A, 0x58);
const PANEL: Color = Color::Indexed(234);
const SELECTED: Color = Color::Rgb(0x2E, 0x3A, 0x52);
const SELECTED_IDLE: Color = Color::Indexed(237);

struct Node {
    path: PathBuf,
    name: String,
    depth: u16,
    is_dir: bool,
    guides: String,
    last: bool,
}

impl Node {
    fn color(&self) -> Color {
        if self.is_dir {
            return BLUE;
        }
        let lower = self.name.to_lowercase();
        if lower.starts_with('.') || lower.ends_with(".lock") {
            return DIM;
        }
        let ext = lower.rsplit_once('.').map(|(_, e)| e).unwrap_or("");
        match ext {
            "rs" | "java" | "kt" | "go" | "c" | "h" | "cpp" | "cc" | "hpp" | "cs" | "swift" => ORANGE,
            "py" | "js" | "mjs" | "cjs" | "ts" | "tsx" | "jsx" | "php" | "rb" | "lua" | "pl" => GOLD,
            "sh" | "bash" | "zsh" | "fish" | "ps1" | "bat" => GREEN,
            "json" | "toml" | "yaml" | "yml" | "xml" | "ini" | "cfg" | "conf" | "env" | "sql" => CYAN,
            "md" | "txt" | "rst" | "pdf" | "png" | "jpg" | "jpeg" | "gif" | "svg" | "ico" => LAVENDER,
            "html" | "htm" | "css" | "scss" | "vue" | "svelte" => MAGENTA,
            _ => TEXT,
        }
    }
}

pub enum Action {
    None,
    Open(PathBuf),
}

pub struct Explorer {
    root: PathBuf,
    nodes: Vec<Node>,
    expanded: HashSet<PathBuf>,
    selected: usize,
    offset: usize,
    height: usize,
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
        };
        ex.refresh();
        ex
    }

    pub fn root(&self) -> &Path {
        &self.root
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
        let Ok(read) = std::fs::read_dir(dir) else { return };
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
        entries.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.to_lowercase().cmp(&b.1.to_lowercase())));
        let count = entries.len();
        for (i, (is_dir, name, path)) in entries.into_iter().enumerate() {
            let last = i + 1 == count;
            self.nodes.push(Node { path: path.clone(), name, depth, is_dir, guides: guides.clone(), last });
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

    pub fn render(&mut self, area: Rect, buf: &mut Buffer, focused: bool) {
        if self.height != area.height as usize {
            self.height = area.height as usize;
            self.clamp();
        }
        let base = Style::default().bg(PANEL);
        buf.set_style(area, base);
        let right = area.x + area.width;
        for (row, node) in self.nodes.iter().enumerate().skip(self.offset).take(area.height as usize) {
            let y = area.y + (row - self.offset) as u16;
            let selected = row == self.selected;
            let bg = match (selected, focused) {
                (true, true) => SELECTED,
                (true, false) => SELECTED_IDLE,
                _ => PANEL,
            };
            let row_style = base.bg(bg);
            buf.set_style(Rect::new(area.x, y, area.width, 1), row_style);
            let marker = if selected && focused { "▌" } else { " " };
            let mut x = buf.set_stringn(area.x, y, marker, area.width as usize, row_style.fg(ORANGE)).0;
            let open = self.expanded.contains(&node.path);
            let mut name_style = row_style.fg(node.color());
            if node.depth == 0 {
                name_style = row_style.fg(ORANGE).add_modifier(Modifier::BOLD);
            } else if node.is_dir && open {
                name_style = name_style.add_modifier(Modifier::BOLD);
            }
            if selected && focused {
                name_style = name_style.add_modifier(Modifier::BOLD);
            }
            let mut pieces: Vec<(String, Style)> = Vec::new();
            if node.depth > 0 {
                let branch = if node.last { "└─ " } else { "├─ " };
                pieces.push((format!("{}{branch}", node.guides), row_style.fg(GUIDE)));
            }
            if node.is_dir {
                let arrow = if open { "▾ " } else { "▸ " };
                pieces.push((arrow.to_string(), row_style.fg(if node.depth == 0 { ORANGE } else { BLUE })));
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
