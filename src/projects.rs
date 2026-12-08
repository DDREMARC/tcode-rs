use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::Sender;

use ratatui::buffer::Buffer;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use unicode_width::UnicodeWidthStr;

use crate::shell::Shell;
use crate::theme::Theme;
use crate::Msg;

const MAX_RECENT: usize = 12;
const MAX_DEPTH: usize = 32;
const LOGOUT_COMMAND: &str = "gh auth logout --hostname github.com";

#[derive(Clone, Debug, PartialEq)]
pub enum Json {
    Null,
    Bool(bool),
    Num(String),
    Str(String),
    Arr(Vec<Json>),
    Obj(Vec<(String, Json)>),
}

struct JsonParser<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> JsonParser<'a> {
    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn next(&mut self) -> Option<u8> {
        let b = self.peek()?;
        self.pos += 1;
        Some(b)
    }

    fn eat(&mut self, b: u8) -> bool {
        if self.peek() == Some(b) {
            self.pos += 1;
            return true;
        }
        false
    }

    fn skip_ws(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.pos += 1;
        }
    }

    fn literal(&mut self, word: &str, value: Json) -> Option<Json> {
        let end = self.pos + word.len();
        if self.bytes.get(self.pos..end)? == word.as_bytes() {
            self.pos = end;
            return Some(value);
        }
        None
    }

    fn value(&mut self, depth: usize) -> Option<Json> {
        if depth > MAX_DEPTH {
            return None;
        }
        self.skip_ws();
        match self.peek()? {
            b'n' => self.literal("null", Json::Null),
            b't' => self.literal("true", Json::Bool(true)),
            b'f' => self.literal("false", Json::Bool(false)),
            b'"' => self.string().map(Json::Str),
            b'[' => self.array(depth),
            b'{' => self.object(depth),
            _ => self.number(),
        }
    }

    fn number(&mut self) -> Option<Json> {
        let start = self.pos;
        while matches!(self.peek(), Some(b'0'..=b'9' | b'+' | b'-' | b'.' | b'e' | b'E')) {
            self.pos += 1;
        }
        let text = std::str::from_utf8(&self.bytes[start..self.pos]).ok()?;
        text.parse::<f64>().ok()?;
        Some(Json::Num(text.to_string()))
    }

    fn hex4(&mut self) -> Option<u32> {
        let mut value = 0;
        for _ in 0..4 {
            value = value * 16 + (self.next()? as char).to_digit(16)?;
        }
        Some(value)
    }

    fn unicode(&mut self) -> Option<char> {
        let high = self.hex4()?;
        if !(0xD800..0xDC00).contains(&high) {
            return char::from_u32(high);
        }
        if self.next()? != b'\\' || self.next()? != b'u' {
            return None;
        }
        let low = self.hex4()?;
        if !(0xDC00..0xE000).contains(&low) {
            return None;
        }
        char::from_u32(0x10000 + ((high - 0xD800) << 10) + (low - 0xDC00))
    }

    fn string(&mut self) -> Option<String> {
        if !self.eat(b'"') {
            return None;
        }
        let mut out = Vec::new();
        loop {
            match self.next()? {
                b'"' => break,
                b'\\' => match self.next()? {
                    b'"' => out.push(b'"'),
                    b'\\' => out.push(b'\\'),
                    b'/' => out.push(b'/'),
                    b'b' => out.push(8),
                    b'f' => out.push(12),
                    b'n' => out.push(b'\n'),
                    b'r' => out.push(b'\r'),
                    b't' => out.push(b'\t'),
                    b'u' => {
                        let mut buf = [0u8; 4];
                        out.extend_from_slice(self.unicode()?.encode_utf8(&mut buf).as_bytes());
                    }
                    _ => return None,
                },
                c if c < 0x20 => return None,
                c => out.push(c),
            }
        }
        String::from_utf8(out).ok()
    }

    fn array(&mut self, depth: usize) -> Option<Json> {
        self.eat(b'[');
        let mut items = Vec::new();
        self.skip_ws();
        if self.eat(b']') {
            return Some(Json::Arr(items));
        }
        loop {
            items.push(self.value(depth + 1)?);
            self.skip_ws();
            if self.eat(b']') {
                return Some(Json::Arr(items));
            }
            if !self.eat(b',') {
                return None;
            }
        }
    }

    fn object(&mut self, depth: usize) -> Option<Json> {
        self.eat(b'{');
        let mut items = Vec::new();
        self.skip_ws();
        if self.eat(b'}') {
            return Some(Json::Obj(items));
        }
        loop {
            self.skip_ws();
            let key = self.string()?;
            self.skip_ws();
            if !self.eat(b':') {
                return None;
            }
            items.push((key, self.value(depth + 1)?));
            self.skip_ws();
            if self.eat(b'}') {
                return Some(Json::Obj(items));
            }
            if !self.eat(b',') {
                return None;
            }
        }
    }
}

impl Json {
    pub fn parse(text: &str) -> Option<Json> {
        let mut parser = JsonParser { bytes: text.as_bytes(), pos: 0 };
        let value = parser.value(0)?;
        parser.skip_ws();
        (parser.pos == parser.bytes.len()).then_some(value)
    }

    pub fn get(&self, key: &str) -> Option<&Json> {
        match self {
            Json::Obj(items) => items.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Json::Str(s) => Some(s),
            _ => None,
        }
    }

    pub fn as_u16(&self) -> Option<u16> {
        match self {
            Json::Num(n) => n.parse::<f64>().ok().filter(|v| (0.0..=65535.0).contains(v)).map(|v| v as u16),
            _ => None,
        }
    }

    pub fn as_array(&self) -> Option<&[Json]> {
        match self {
            Json::Arr(items) => Some(items),
            _ => None,
        }
    }

    pub fn render(&self) -> String {
        let mut out = String::new();
        self.write(&mut out, 0);
        out.push('\n');
        out
    }

    fn write(&self, out: &mut String, level: usize) {
        match self {
            Json::Null => out.push_str("null"),
            Json::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
            Json::Num(n) => out.push_str(n),
            Json::Str(s) => Self::write_string(out, s),
            Json::Arr(items) if items.is_empty() => out.push_str("[]"),
            Json::Obj(items) if items.is_empty() => out.push_str("{}"),
            Json::Arr(items) => {
                out.push_str("[\n");
                for (i, item) in items.iter().enumerate() {
                    if i > 0 {
                        out.push_str(",\n");
                    }
                    out.push_str(&"  ".repeat(level + 1));
                    item.write(out, level + 1);
                }
                out.push('\n');
                out.push_str(&"  ".repeat(level));
                out.push(']');
            }
            Json::Obj(items) => {
                out.push_str("{\n");
                for (i, (key, item)) in items.iter().enumerate() {
                    if i > 0 {
                        out.push_str(",\n");
                    }
                    out.push_str(&"  ".repeat(level + 1));
                    Self::write_string(out, key);
                    out.push_str(": ");
                    item.write(out, level + 1);
                }
                out.push('\n');
                out.push_str(&"  ".repeat(level));
                out.push('}');
            }
        }
    }

    fn write_string(out: &mut String, text: &str) {
        out.push('"');
        for c in text.chars() {
            match c {
                '"' => out.push_str("\\\""),
                '\\' => out.push_str("\\\\"),
                '\n' => out.push_str("\\n"),
                '\r' => out.push_str("\\r"),
                '\t' => out.push_str("\\t"),
                c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
                c => out.push(c),
            }
        }
        out.push('"');
    }
}

#[derive(Clone)]
pub struct ProjectStore {
    file: PathBuf,
}

impl ProjectStore {
    pub fn new(file: PathBuf) -> Self {
        Self { file }
    }

    pub fn at_default(home: &Path) -> Self {
        Self::new(Self::default_file(home))
    }

    fn default_file(home: &Path) -> PathBuf {
        let env_dir = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from);
        let dir = if cfg!(windows) {
            env_dir("APPDATA").unwrap_or_else(|| home.join("AppData").join("Roaming"))
        } else {
            env_dir("XDG_CONFIG_HOME").unwrap_or_else(|| home.join(".config"))
        };
        dir.join("tcode").join("state.json")
    }

    fn load(&self) -> Vec<(String, Json)> {
        let text = std::fs::read_to_string(&self.file).ok();
        match text.as_deref().and_then(Json::parse) {
            Some(Json::Obj(items)) => items,
            _ => Vec::new(),
        }
    }

    fn stored_recent(items: &[(String, Json)]) -> Vec<String> {
        items
            .iter()
            .find(|(k, _)| k == "recent")
            .and_then(|(_, v)| v.as_array())
            .map(|list| list.iter().filter_map(|j| j.as_str().map(str::to_string)).collect())
            .unwrap_or_default()
    }

    pub fn recent(&self) -> Vec<PathBuf> {
        let mut out: Vec<PathBuf> = Vec::new();
        for text in Self::stored_recent(&self.load()) {
            let path = PathBuf::from(text);
            if path.is_dir() && !out.contains(&path) {
                out.push(path);
            }
        }
        out
    }

    pub fn add_recent(&self, path: &Path) -> io::Result<()> {
        let mut items = self.load();
        let current = path.to_string_lossy().into_owned();
        let mut list = vec![current.clone()];
        list.extend(Self::stored_recent(&items).into_iter().filter(|p| *p != current));
        list.truncate(MAX_RECENT);
        let value = Json::Arr(list.into_iter().map(Json::Str).collect());
        match items.iter_mut().find(|(k, _)| k == "recent") {
            Some(entry) => entry.1 = value,
            None => items.push(("recent".to_string(), value)),
        }
        self.save(&Json::Obj(items).render())
    }

    pub fn dir(&self) -> Option<&Path> {
        self.file.parent()
    }

    pub fn ui(&self) -> Option<Json> {
        self.load().into_iter().find(|(k, _)| k == "ui").map(|(_, v)| v)
    }

    pub fn set_ui(&self, fields: Vec<(String, Json)>) -> io::Result<()> {
        let mut items = self.load();
        let at = match items.iter().position(|(k, _)| k == "ui") {
            Some(i) => i,
            None => {
                items.push(("ui".to_string(), Json::Obj(Vec::new())));
                items.len() - 1
            }
        };
        let mut ui = match std::mem::replace(&mut items[at].1, Json::Null) {
            Json::Obj(existing) => existing,
            _ => Vec::new(),
        };
        for (key, value) in fields {
            match ui.iter_mut().find(|(k, _)| *k == key) {
                Some(entry) => entry.1 = value,
                None => ui.push((key, value)),
            }
        }
        items[at].1 = Json::Obj(ui);
        self.save(&Json::Obj(items).render())
    }

    fn save(&self, text: &str) -> io::Result<()> {
        if let Some(parent) = self.file.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut tmp = self.file.clone().into_os_string();
        tmp.push(format!(".{}.tmp", std::process::id()));
        let tmp = PathBuf::from(tmp);
        let result = std::fs::write(&tmp, text).and_then(|_| std::fs::rename(&tmp, &self.file));
        if result.is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
        result
    }
}

#[derive(Clone)]
pub struct Places {
    home: PathBuf,
    base: PathBuf,
}

impl Places {
    #[cfg(test)]
    pub fn new(home: PathBuf, base: PathBuf) -> Self {
        Self { home, base }
    }

    pub fn detect() -> Self {
        let var = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from);
        let home = var("HOME").or_else(|| var("USERPROFILE")).unwrap_or_else(|| PathBuf::from("."));
        let base = var("TCODE_PROJECTS_DIR").unwrap_or_else(|| home.join("Proyectos"));
        Self { home, base }
    }

    pub fn home(&self) -> &Path {
        &self.home
    }

    pub fn base(&self) -> &Path {
        &self.base
    }

    pub fn expand(&self, text: &str) -> PathBuf {
        let text = text.trim();
        if text == "~" {
            return self.home.clone();
        }
        match text.strip_prefix("~/") {
            Some(rest) => self.home.join(rest),
            None => PathBuf::from(text),
        }
    }

    pub fn short(&self, path: &Path) -> String {
        match path.strip_prefix(&self.home) {
            Ok(rest) if rest.as_os_str().is_empty() => "~".to_string(),
            Ok(rest) => format!("~/{}", rest.display()),
            Err(_) => path.display().to_string(),
        }
    }

    pub fn local_projects(&self) -> Vec<PathBuf> {
        let Ok(read) = std::fs::read_dir(&self.base) else { return Vec::new() };
        let mut dirs: Vec<PathBuf> = read
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_dir() && !p.file_name().is_some_and(|n| n.to_string_lossy().starts_with('.')))
            .collect();
        dirs.sort_by_key(|p| p.file_name().map(|n| n.to_string_lossy().to_lowercase()));
        dirs
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct CloneSpec {
    src: String,
}

impl CloneSpec {
    pub fn parse(text: &str) -> Option<Self> {
        let src = text.trim();
        (!src.is_empty()).then(|| Self { src: src.to_string() })
    }

    pub fn name(&self) -> String {
        let tail = self.src.trim_end_matches('/').rsplit(['/', ':']).next().unwrap_or("");
        let name = tail.strip_suffix(".git").unwrap_or(tail);
        if name.is_empty() || name == "." || name == ".." {
            return "proyecto".to_string();
        }
        name.to_string()
    }

    pub fn is_short_github(&self) -> bool {
        let word = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_alphanumeric() || "_.-".contains(c));
        match self.src.split_once('/') {
            Some((owner, repo)) => word(owner) && word(repo),
            None => false,
        }
    }

    pub fn command(&self, dest: &Path, base: &Path) -> String {
        self.command_with(Shell::native(), dest, base)
    }

    pub fn command_with(&self, sh: Shell, dest: &Path, base: &Path) -> String {
        let dest_text = dest.to_string_lossy();
        let (dest_q, src) = (sh.quote(&dest_text), sh.quote(&self.src));
        let fetch = if self.is_short_github() {
            format!("gh repo clone {src} {dest_q}")
        } else {
            format!("git clone -- {src} {dest_q}")
        };
        sh.chain(&[sh.mkdir_p(&base.to_string_lossy()), fetch, sh.cd(&dest_text)])
    }
}

fn login_command(sh: Shell) -> String {
    sh.chain(&[
        "gh auth login --hostname github.com --git-protocol https --web".to_string(),
        "gh auth setup-git".to_string(),
        sh.echo(""),
        sh.echo("✔ Sesión iniciada. Vuelve con F6."),
    ])
}

#[derive(Clone, Debug, PartialEq)]
pub struct Repo {
    pub full_name: String,
    pub description: String,
}

impl Repo {
    pub fn parse_list(text: &str) -> Option<Vec<Repo>> {
        let json = Json::parse(text)?;
        let repos = json
            .as_array()?
            .iter()
            .filter_map(|item| {
                let full_name = item.get("nameWithOwner")?.as_str()?.to_string();
                let description = item.get("description").and_then(Json::as_str).unwrap_or("").to_string();
                Some(Repo { full_name, description })
            })
            .collect();
        Some(repos)
    }
}

struct Gh;

impl Gh {
    fn run(args: &[&str]) -> Result<String, String> {
        let out = Command::new("gh")
            .args(args)
            .env("GH_PROMPT_DISABLED", "1")
            .env("NO_COLOR", "1")
            .stdin(Stdio::null())
            .output()
            .map_err(|e| match e.kind() {
                io::ErrorKind::NotFound => "gh no está instalado".to_string(),
                _ => format!("no se pudo ejecutar gh: {e}"),
            })?;
        if out.status.success() {
            return Ok(String::from_utf8_lossy(&out.stdout).into_owned());
        }
        let err = String::from_utf8_lossy(&out.stderr);
        if err.contains("gh auth login") {
            return Err("Sin sesión en GitHub: inicia sesión primero".to_string());
        }
        let last = err.lines().rev().map(str::trim).find(|l| !l.is_empty());
        Err(last.unwrap_or("gh falló").to_string())
    }

    fn spawn_account(tx: Sender<Msg>) {
        std::thread::spawn(move || {
            let user = Gh::run(&["api", "user", "--jq", ".login"])
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
            let _ = tx.send(Msg::Account(user));
        });
    }

    fn spawn_repos(tx: Sender<Msg>) {
        std::thread::spawn(move || {
            let result = Gh::run(&["repo", "list", "--limit", "200", "--json", "nameWithOwner,description"])
                .and_then(|text| Repo::parse_list(&text).ok_or_else(|| "respuesta inesperada de gh".to_string()));
            let _ = tx.send(Msg::Repos(result));
        });
    }
}

pub struct LineInput {
    text: String,
    cursor: usize,
}

impl LineInput {
    pub fn new(text: &str) -> Self {
        Self { text: text.to_string(), cursor: text.chars().count() }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    fn byte_at(&self, chars: usize) -> usize {
        self.text.char_indices().nth(chars).map(|(i, _)| i).unwrap_or(self.text.len())
    }

    pub fn insert_str(&mut self, s: &str) {
        let clean: String = s.chars().filter(|c| !c.is_control()).collect();
        let at = self.byte_at(self.cursor);
        self.text.insert_str(at, &clean);
        self.cursor += clean.chars().count();
    }

    pub fn handle(&mut self, k: KeyEvent) -> bool {
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        let alt = k.modifiers.contains(KeyModifiers::ALT);
        let len = self.text.chars().count();
        match k.code {
            KeyCode::Char('u') if ctrl => {
                self.text.clear();
                self.cursor = 0;
            }
            KeyCode::Char(c) if !ctrl && !alt => self.insert_str(&c.to_string()),
            KeyCode::Backspace if self.cursor > 0 => {
                self.cursor -= 1;
                let at = self.byte_at(self.cursor);
                self.text.remove(at);
            }
            KeyCode::Delete if self.cursor < len => {
                let at = self.byte_at(self.cursor);
                self.text.remove(at);
            }
            KeyCode::Left => {
                self.cursor = self.cursor.saturating_sub(1);
                return false;
            }
            KeyCode::Right => {
                self.cursor = (self.cursor + 1).min(len);
                return false;
            }
            KeyCode::Home => {
                self.cursor = 0;
                return false;
            }
            KeyCode::End => {
                self.cursor = len;
                return false;
            }
            _ => return false,
        }
        true
    }

    fn cursor_column(&self) -> usize {
        self.text[..self.byte_at(self.cursor)].width()
    }
}

#[derive(Default)]
struct ListState {
    selected: usize,
    offset: usize,
    height: usize,
}

impl ListState {
    fn set_height(&mut self, height: usize, len: usize) {
        self.height = height;
        self.clamp(len);
    }

    fn page(&self) -> isize {
        self.height.max(1) as isize
    }

    fn clamp(&mut self, len: usize) {
        let h = self.height.max(1);
        if self.selected < self.offset {
            self.offset = self.selected;
        } else if self.selected >= self.offset + h {
            self.offset = self.selected + 1 - h;
        }
        self.offset = self.offset.min(len.saturating_sub(h));
    }

    fn select(&mut self, index: isize, len: usize) {
        self.selected = index.clamp(0, (len as isize - 1).max(0)) as usize;
        self.clamp(len);
    }

    fn scroll(&mut self, delta: isize, len: usize) {
        let max = len.saturating_sub(self.height.max(1)) as isize;
        self.offset = (self.offset as isize + delta).clamp(0, max) as usize;
    }
}

enum Load {
    Loading,
    Failed(String),
    Ready(Vec<Repo>),
}

pub struct RepoPicker {
    load: Load,
    filter: LineInput,
    list: ListState,
}

impl RepoPicker {
    pub fn new() -> Self {
        Self { load: Load::Loading, filter: LineInput::new(""), list: ListState::default() }
    }

    pub fn finish(&mut self, result: Result<Vec<Repo>, String>) {
        self.load = match result {
            Ok(repos) => Load::Ready(repos),
            Err(e) => Load::Failed(e),
        };
        self.list = ListState { height: self.list.height, ..ListState::default() };
    }

    fn matches(&self) -> Vec<&Repo> {
        let Load::Ready(repos) = &self.load else { return Vec::new() };
        let needle = self.filter.text().to_lowercase();
        repos
            .iter()
            .filter(|r| {
                needle.is_empty()
                    || r.full_name.to_lowercase().contains(&needle)
                    || r.description.to_lowercase().contains(&needle)
            })
            .collect()
    }

    fn chosen(&self) -> Option<String> {
        self.matches().get(self.list.selected).map(|r| r.full_name.clone())
    }

    fn row(&self, row: usize) -> Option<String> {
        self.matches().get(self.list.offset + row).map(|r| r.full_name.clone())
    }

    fn move_by(&mut self, delta: isize) {
        let len = self.matches().len();
        self.list.select(self.list.selected as isize + delta, len);
    }

    fn type_key(&mut self, k: KeyEvent) {
        if self.filter.handle(k) {
            self.list = ListState { height: self.list.height, ..ListState::default() };
        }
    }

    fn render(&mut self, area: Rect, buf: &mut Buffer, theme: &Theme) {
        let count = self.matches().len();
        self.list.set_height(area.height as usize, count);
        let matches = self.matches();
        let message = match &self.load {
            Load::Loading => Some(("Cargando repositorios de GitHub…", theme.dim)),
            Load::Failed(e) => Some((e.as_str(), theme.failed)),
            Load::Ready(_) if count == 0 => Some(("Sin resultados", theme.dim)),
            Load::Ready(_) => None,
        };
        if let Some((text, color)) = message {
            buf.set_stringn(area.x + 2, area.y, text, area.width.saturating_sub(2) as usize, Style::default().fg(color));
            return;
        }
        for (i, repo) in matches.iter().enumerate().skip(self.list.offset).take(area.height as usize) {
            let y = area.y + (i - self.list.offset) as u16;
            let mut name_style = Style::default().fg(theme.text).add_modifier(Modifier::BOLD);
            let mut desc_style = Style::default().fg(theme.dim);
            if i == self.list.selected {
                name_style = name_style.bg(theme.row_focus);
                desc_style = desc_style.bg(theme.row_focus);
                buf.set_style(Rect::new(area.x, y, area.width, 1), Style::default().bg(theme.row_focus));
            }
            let width = area.width as usize;
            let (x, _) = buf.set_stringn(area.x + 2, y, &repo.full_name, width.saturating_sub(2), name_style);
            let used = (x - area.x) as usize;
            if !repo.description.is_empty() && used + 3 < width {
                buf.set_stringn(x, y, format!("  {}", repo.description), width - used, desc_style);
            }
        }
    }
}

pub enum Outcome {
    None,
    Close,
    Open(PathBuf),
    Status(String),
    Run { command: String, note: String },
}

#[derive(Clone, Copy, PartialEq)]
enum PromptKind {
    Open,
    Clone,
}

enum Mode {
    List,
    Prompt(PromptKind, LineInput),
    Repos(RepoPicker),
}

enum Entry {
    Header(&'static str),
    OpenFolder,
    CloneUrl,
    Repos,
    Account,
    Project(PathBuf),
}

impl Entry {
    fn selectable(&self) -> bool {
        !matches!(self, Entry::Header(_))
    }
}

pub struct ProjectsScreen {
    places: Places,
    store: ProjectStore,
    tx: Sender<Msg>,
    visible: bool,
    entries: Vec<Entry>,
    list: ListState,
    user: Option<String>,
    checked: bool,
    mode: Mode,
    list_area: Rect,
}

impl ProjectsScreen {
    pub fn new(places: Places, store: ProjectStore, tx: Sender<Msg>) -> Self {
        Self {
            places,
            store,
            tx,
            visible: false,
            entries: Vec::new(),
            list: ListState::default(),
            user: None,
            checked: false,
            mode: Mode::List,
            list_area: Rect::default(),
        }
    }

    pub fn visible(&self) -> bool {
        self.visible
    }

    pub fn show(&mut self) {
        self.visible = true;
        self.mode = Mode::List;
        self.reload();
        Gh::spawn_account(self.tx.clone());
    }

    pub fn hide(&mut self) {
        self.visible = false;
        self.mode = Mode::List;
    }

    pub fn remember(&self, path: &Path) -> io::Result<()> {
        self.store.add_recent(path)
    }

    pub fn set_user(&mut self, user: Option<String>) {
        self.user = user;
        self.checked = true;
    }

    pub fn set_repos(&mut self, result: Result<Vec<Repo>, String>) {
        if let Mode::Repos(picker) = &mut self.mode {
            picker.finish(result);
        }
    }

    fn reload(&mut self) {
        let recent = self.store.recent();
        let local: Vec<PathBuf> = self.places.local_projects().into_iter().filter(|p| !recent.contains(p)).collect();
        let mut entries = vec![Entry::Header("ACCIONES"), Entry::OpenFolder, Entry::CloneUrl, Entry::Repos, Entry::Account];
        if !recent.is_empty() {
            entries.push(Entry::Header("RECIENTES"));
            entries.extend(recent.iter().cloned().map(Entry::Project));
        }
        if !local.is_empty() {
            entries.push(Entry::Header("LOCALES"));
            entries.extend(local.into_iter().map(Entry::Project));
        }
        let first_project = entries.iter().position(|e| matches!(e, Entry::Project(_)));
        self.entries = entries;
        self.list = ListState { height: self.list.height, ..ListState::default() };
        self.list.select(first_project.unwrap_or(1) as isize, self.entries.len());
    }

    fn go(&mut self, target: isize, dir: isize) {
        let len = self.entries.len() as isize;
        if len == 0 {
            return;
        }
        let mut i = target.clamp(0, len - 1);
        while i >= 0 && i < len && !self.entries[i as usize].selectable() {
            i += dir;
        }
        if i >= 0 && i < len {
            self.list.select(i, len as usize);
            if self.entries[..i as usize].iter().all(|e| !e.selectable()) {
                self.list.offset = 0;
            }
        }
    }

    fn clone_outcome(&self, text: &str) -> Outcome {
        let Some(spec) = CloneSpec::parse(text) else {
            return Outcome::Status("Falta la URL o dueño/repo".to_string());
        };
        let dest = self.places.base().join(spec.name());
        if dest.is_dir() {
            return Outcome::Open(dest);
        }
        if dest.exists() {
            return Outcome::Status(format!("Ya existe {} y no es una carpeta", self.places.short(&dest)));
        }
        Outcome::Run {
            command: spec.command(&dest, self.places.base()),
            note: format!("Clonando {} en la terminal. Cuando termine, abre {} desde F6", spec.name(), spec.name()),
        }
    }

    fn open_outcome(&self, text: &str) -> Outcome {
        match crate::shell::canonical(&self.places.expand(text)) {
            Ok(path) if path.is_dir() => Outcome::Open(path),
            _ => Outcome::Status(format!("No existe la carpeta {}", text.trim())),
        }
    }

    fn activate(&mut self, index: usize) -> Outcome {
        match self.entries.get(index) {
            Some(Entry::OpenFolder) => {
                let start = format!("{}/", self.places.short(self.places.base()));
                self.mode = Mode::Prompt(PromptKind::Open, LineInput::new(&start));
            }
            Some(Entry::CloneUrl) => self.mode = Mode::Prompt(PromptKind::Clone, LineInput::new("")),
            Some(Entry::Repos) if self.checked && self.user.is_none() => {
                return Outcome::Status("Inicia sesión en GitHub primero".to_string());
            }
            Some(Entry::Repos) => {
                self.mode = Mode::Repos(RepoPicker::new());
                Gh::spawn_repos(self.tx.clone());
            }
            Some(Entry::Account) if self.user.is_some() => {
                let note = "Cerrando sesión de GitHub en la terminal".to_string();
                return Outcome::Run { command: LOGOUT_COMMAND.to_string(), note };
            }
            Some(Entry::Account) => {
                let note = "Sigue los pasos en la terminal y vuelve con F6".to_string();
                return Outcome::Run { command: login_command(Shell::native()), note };
            }
            Some(Entry::Project(path)) => return Outcome::Open(path.clone()),
            _ => {}
        }
        Outcome::None
    }

    pub fn key(&mut self, k: KeyEvent) -> Outcome {
        match &mut self.mode {
            Mode::List => self.list_key(k),
            Mode::Prompt(..) => self.prompt_key(k),
            Mode::Repos(_) => self.repos_key(k),
        }
    }

    fn list_key(&mut self, k: KeyEvent) -> Outcome {
        let s = self.list.selected as isize;
        let page = self.list.page();
        match k.code {
            KeyCode::Esc => return Outcome::Close,
            KeyCode::Up => self.go(s - 1, -1),
            KeyCode::Down => self.go(s + 1, 1),
            KeyCode::PageUp => self.go(s - page, -1),
            KeyCode::PageDown => self.go(s + page, 1),
            KeyCode::Home => self.go(0, 1),
            KeyCode::End => self.go(isize::MAX / 2, -1),
            KeyCode::Enter => return self.activate(self.list.selected),
            _ => {}
        }
        Outcome::None
    }

    fn prompt_key(&mut self, k: KeyEvent) -> Outcome {
        let Mode::Prompt(kind, input) = &mut self.mode else { return Outcome::None };
        match k.code {
            KeyCode::Esc => self.mode = Mode::List,
            KeyCode::Enter => {
                let text = input.text().to_string();
                return match kind {
                    PromptKind::Open => self.open_outcome(&text),
                    PromptKind::Clone => self.clone_outcome(&text),
                };
            }
            _ => {
                input.handle(k);
            }
        }
        Outcome::None
    }

    fn repos_key(&mut self, k: KeyEvent) -> Outcome {
        let Mode::Repos(picker) = &mut self.mode else { return Outcome::None };
        let page = picker.list.page();
        match k.code {
            KeyCode::Esc => self.mode = Mode::List,
            KeyCode::Up => picker.move_by(-1),
            KeyCode::Down => picker.move_by(1),
            KeyCode::PageUp => picker.move_by(-page),
            KeyCode::PageDown => picker.move_by(page),
            KeyCode::Enter => {
                if let Some(name) = picker.chosen() {
                    return self.clone_outcome(&name);
                }
            }
            _ => picker.type_key(k),
        }
        Outcome::None
    }

    pub fn paste(&mut self, text: &str) {
        match &mut self.mode {
            Mode::Prompt(_, input) => input.insert_str(text),
            Mode::Repos(picker) => {
                picker.filter.insert_str(text);
                picker.list = ListState { height: picker.list.height, ..ListState::default() };
            }
            Mode::List => {}
        }
    }

    pub fn mouse(&mut self, m: MouseEvent) -> Outcome {
        let inside = self.list_area.contains(ratatui::layout::Position::new(m.column, m.row));
        let row = m.row.saturating_sub(self.list_area.y) as usize;
        match m.kind {
            MouseEventKind::Down(MouseButton::Left) if inside => self.click(row),
            MouseEventKind::ScrollUp => self.wheel(-3),
            MouseEventKind::ScrollDown => self.wheel(3),
            _ => Outcome::None,
        }
    }

    fn wheel(&mut self, delta: isize) -> Outcome {
        match &mut self.mode {
            Mode::List => self.list.scroll(delta, self.entries.len()),
            Mode::Repos(picker) => {
                let len = picker.matches().len();
                picker.list.scroll(delta, len);
            }
            Mode::Prompt(..) => {}
        }
        Outcome::None
    }

    fn click(&mut self, row: usize) -> Outcome {
        match &mut self.mode {
            Mode::List => {
                let index = self.list.offset + row;
                if self.entries.get(index).is_some_and(Entry::selectable) {
                    self.list.select(index as isize, self.entries.len());
                    return self.activate(index);
                }
                Outcome::None
            }
            Mode::Repos(picker) => match picker.row(row) {
                Some(name) => self.clone_outcome(&name),
                None => Outcome::None,
            },
            Mode::Prompt(..) => Outcome::None,
        }
    }

    pub fn render(&mut self, area: Rect, buf: &mut Buffer, theme: &Theme) -> Option<(u16, u16)> {
        let width = area.width as usize;
        let text = |buf: &mut Buffer, x: u16, y: u16, s: &str, style: Style| {
            buf.set_stringn(x, y, s, (area.right().saturating_sub(x)) as usize, style).0
        };
        let base = Style::default().fg(theme.text);
        let dim = Style::default().fg(theme.dim);
        let title = Style::default().fg(theme.main).add_modifier(Modifier::BOLD);
        let prompt = Style::default().fg(theme.text).bg(theme.row_idle);
        let x = text(buf, area.x + 1, area.y, "Proyectos", title);
        let account = match (&self.user, self.checked) {
            (Some(user), _) => (format!("   ● GitHub: {user}"), theme.done),
            (None, true) => ("   ○ GitHub: sin sesión".to_string(), theme.dim),
            (None, false) => ("   … GitHub: comprobando".to_string(), theme.dim),
        };
        text(buf, x, area.y, &account.0, Style::default().fg(account.1));

        let mut cursor = None;
        let mut top = area.y + 2;
        let hint;
        match &mut self.mode {
            Mode::List => hint = "↑↓ elegir · Enter abrir · Esc cerrar · F6 alternar · Ctrl+Q salir",
            Mode::Prompt(kind, input) => {
                let label = match kind {
                    PromptKind::Open => "Abrir carpeta (ruta, ~ es tu home)",
                    PromptKind::Clone => "Clonar (URL de git o dueño/repo de GitHub)",
                };
                text(buf, area.x + 1, area.y + 2, label, dim);
                buf.set_style(Rect::new(area.x + 1, area.y + 3, area.width.saturating_sub(2), 1), prompt);
                text(buf, area.x + 2, area.y + 3, input.text(), prompt);
                let col = area.x + 2 + input.cursor_column() as u16;
                if col < area.right() {
                    cursor = Some((col, area.y + 3));
                }
                top = area.y + 5;
                hint = "Enter confirmar · Esc cancelar";
            }
            Mode::Repos(picker) => {
                text(buf, area.x + 1, area.y + 2, "Mis repos de GitHub · escribe para filtrar", dim);
                buf.set_style(Rect::new(area.x + 1, area.y + 3, area.width.saturating_sub(2), 1), prompt);
                text(buf, area.x + 2, area.y + 3, picker.filter.text(), prompt);
                let col = area.x + 2 + picker.filter.cursor_column() as u16;
                if col < area.right() {
                    cursor = Some((col, area.y + 3));
                }
                top = area.y + 5;
                hint = "↑↓ elegir · Enter clonar y abrir · Esc volver";
            }
        }
        let bottom = area.bottom().saturating_sub(1);
        text(buf, area.x + 1, bottom, hint, dim);
        let rows = bottom.saturating_sub(top).saturating_sub(1);
        self.list_area = Rect::new(area.x, top, area.width, rows);
        let list_area = self.list_area;
        if let Mode::Repos(picker) = &mut self.mode {
            picker.render(list_area, buf, theme);
            return cursor;
        }
        let selecting = matches!(self.mode, Mode::List);
        self.list.set_height(rows as usize, self.entries.len());
        for (i, entry) in self.entries.iter().enumerate().skip(self.list.offset).take(rows as usize) {
            let y = top + (i - self.list.offset) as u16;
            let mut style = base;
            let mut muted = dim;
            if selecting && i == self.list.selected {
                style = style.fg(theme.text).bg(theme.row_focus);
                muted = muted.bg(theme.row_focus);
                buf.set_style(Rect::new(area.x, y, area.width, 1), Style::default().bg(theme.row_focus));
            }
            match entry {
                Entry::Header(name) => {
                    text(buf, area.x + 1, y, name, dim.add_modifier(Modifier::BOLD));
                }
                Entry::OpenFolder => {
                    text(buf, area.x + 2, y, "Abrir una carpeta…", style);
                }
                Entry::CloneUrl => {
                    text(buf, area.x + 2, y, "Clonar desde URL o dueño/repo…", style);
                }
                Entry::Repos => {
                    text(buf, area.x + 2, y, "Mis repos de GitHub…", style);
                }
                Entry::Account => {
                    let label = match &self.user {
                        Some(user) => format!("Cerrar sesión de GitHub ({user})"),
                        None => "Iniciar sesión en GitHub".to_string(),
                    };
                    text(buf, area.x + 2, y, &label, style);
                }
                Entry::Project(path) => {
                    let git = path.join(".git").exists();
                    let icon_style = if git { style.fg(theme.main) } else { muted };
                    text(buf, area.x + 2, y, if git { "⎇" } else { "▢" }, icon_style);
                    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    let x = text(buf, area.x + 4, y, &name, style.add_modifier(Modifier::BOLD));
                    if path.parent() != Some(self.places.base()) && (x - area.x) as usize + 4 < width {
                        let parent = path.parent().map(|p| self.places.short(p)).unwrap_or_default();
                        text(buf, x + 2, y, &parent, muted);
                    }
                }
            }
        }
        cursor
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static COUNTER: AtomicUsize = AtomicUsize::new(0);

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            let n = COUNTER.fetch_add(1, Ordering::SeqCst);
            let dir = std::env::temp_dir().join(format!("tcode-test-{}-{n}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn dir(&self, name: &str) -> PathBuf {
            let path = self.0.join(name);
            std::fs::create_dir_all(&path).unwrap();
            path
        }

        fn store(&self) -> ProjectStore {
            ProjectStore::new(self.0.join("cfg").join("tcode").join("state.json"))
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn spec(text: &str) -> CloneSpec {
        CloneSpec::parse(text).unwrap()
    }

    #[test]
    fn missing_file_gives_no_recent() {
        let tmp = TempDir::new();
        assert!(tmp.store().recent().is_empty());
    }

    #[test]
    fn corrupt_file_is_ignored() {
        let tmp = TempDir::new();
        let store = tmp.store();
        std::fs::create_dir_all(tmp.0.join("cfg").join("tcode")).unwrap();
        std::fs::write(&store.file, "{no es json").unwrap();
        assert!(store.recent().is_empty());
        let a = tmp.dir("a");
        store.add_recent(&a).unwrap();
        assert_eq!(store.recent(), vec![a]);
    }

    #[test]
    fn add_recent_puts_latest_first_and_dedupes() {
        let tmp = TempDir::new();
        let store = tmp.store();
        let (a, b) = (tmp.dir("a"), tmp.dir("b"));
        store.add_recent(&a).unwrap();
        store.add_recent(&b).unwrap();
        store.add_recent(&a).unwrap();
        assert_eq!(store.recent(), vec![a, b]);
    }

    #[test]
    fn recent_is_capped_at_twelve() {
        let tmp = TempDir::new();
        let store = tmp.store();
        let dirs: Vec<PathBuf> = (0..15).map(|i| tmp.dir(&format!("p{i}"))).collect();
        for d in &dirs {
            store.add_recent(d).unwrap();
        }
        let recent = store.recent();
        assert_eq!(recent.len(), MAX_RECENT);
        assert_eq!(recent[0], dirs[14]);
        assert_eq!(recent[11], dirs[3]);
    }

    #[test]
    fn recent_skips_missing_dirs() {
        let tmp = TempDir::new();
        let store = tmp.store();
        let (a, b) = (tmp.dir("a"), tmp.dir("b"));
        store.add_recent(&a).unwrap();
        store.add_recent(&b).unwrap();
        std::fs::remove_dir_all(&b).unwrap();
        assert_eq!(store.recent(), vec![a]);
    }

    #[test]
    fn round_trip_with_odd_names() {
        let tmp = TempDir::new();
        let store = tmp.store();
        // Windows no permite comillas dobles, barras invertidas ni tabulaciones en nombres.
        let mut names = vec!["con espacios", "comilla's", "ñandú ✔ 日本"];
        if cfg!(unix) {
            names.extend(["comi\"lla", "back\\slash", "tab\tnombre"]);
        }
        let dirs: Vec<PathBuf> = names.iter().map(|n| tmp.dir(n)).collect();
        for d in &dirs {
            store.add_recent(d).unwrap();
        }
        let mut expected = dirs.clone();
        expected.reverse();
        assert_eq!(store.recent(), expected);
    }

    #[test]
    fn other_keys_are_preserved() {
        let tmp = TempDir::new();
        let store = tmp.store();
        std::fs::create_dir_all(tmp.0.join("cfg").join("tcode")).unwrap();
        std::fs::write(&store.file, "{\"theme\": \"x\", \"n\": 3, \"recent\": []}").unwrap();
        store.add_recent(&tmp.dir("a")).unwrap();
        let json = Json::parse(&std::fs::read_to_string(&store.file).unwrap()).unwrap();
        assert_eq!(json.get("theme").and_then(Json::as_str), Some("x"));
        assert_eq!(json.get("n"), Some(&Json::Num("3".to_string())));
    }

    #[test]
    fn ui_prefs_keep_recent_and_unknown_keys() {
        let tmp = TempDir::new();
        let store = tmp.store();
        std::fs::create_dir_all(tmp.0.join("cfg").join("tcode")).unwrap();
        std::fs::write(&store.file, "{\"extra\": 1, \"ui\": {\"otra\": true, \"theme\": \"mono\"}}").unwrap();
        let a = tmp.dir("a");
        store.add_recent(&a).unwrap();
        store.set_ui(vec![("theme".to_string(), Json::Str("retro".to_string()))]).unwrap();
        let json = Json::parse(&std::fs::read_to_string(&store.file).unwrap()).unwrap();
        assert_eq!(json.get("extra"), Some(&Json::Num("1".to_string())));
        assert_eq!(store.recent(), vec![a]);
        let ui = store.ui().unwrap();
        assert_eq!(ui.get("theme").and_then(Json::as_str), Some("retro"));
        assert_eq!(ui.get("otra"), Some(&Json::Bool(true)));
    }

    #[test]
    fn ui_is_created_when_missing() {
        let tmp = TempDir::new();
        let store = tmp.store();
        assert!(store.ui().is_none());
        store.set_ui(vec![("split".to_string(), Json::Num("300".to_string()))]).unwrap();
        assert_eq!(store.ui().and_then(|u| u.get("split").and_then(Json::as_u16)), Some(300));
    }

    #[test]
    fn written_shape_is_recent_array() {
        let tmp = TempDir::new();
        let store = tmp.store();
        store.add_recent(&tmp.dir("a")).unwrap();
        let json = Json::parse(&std::fs::read_to_string(&store.file).unwrap()).unwrap();
        assert_eq!(json.get("recent").and_then(Json::as_array).map(<[Json]>::len), Some(1));
    }

    #[test]
    fn json_reads_escapes_and_surrogates() {
        let json = Json::parse("[\"\\u00f1\\n\\ud83d\\ude00\", \"\\\"\"]").unwrap();
        let items = json.as_array().unwrap();
        assert_eq!(items[0].as_str(), Some("ñ\n😀"));
        assert_eq!(items[1].as_str(), Some("\""));
    }

    #[test]
    fn json_rejects_garbage() {
        assert!(Json::parse("").is_none());
        assert!(Json::parse("{\"a\": }").is_none());
        assert!(Json::parse("[1, 2").is_none());
        assert!(Json::parse("[] x").is_none());
        assert!(Json::parse(&"[".repeat(500)).is_none());
    }

    #[test]
    fn name_from_sources() {
        assert_eq!(spec("owner/repo").name(), "repo");
        assert_eq!(spec("https://github.com/owner/repo").name(), "repo");
        assert_eq!(spec("https://github.com/owner/repo.git").name(), "repo");
        assert_eq!(spec("https://github.com/owner/repo/").name(), "repo");
        assert_eq!(spec("git@github.com:owner/repo.git").name(), "repo");
        assert_eq!(spec("ssh://git@host:2222/o/r.git").name(), "r");
        assert_eq!(spec("a/..").name(), "proyecto");
        assert_eq!(spec("  owner/mi.repo  ").name(), "mi.repo");
    }

    #[test]
    fn short_github_detection() {
        assert!(spec("owner/repo").is_short_github());
        assert!(spec("o-w_n.er/re.po-1").is_short_github());
        assert!(!spec("https://github.com/owner/repo").is_short_github());
        assert!(!spec("git@github.com:owner/repo.git").is_short_github());
        assert!(!spec("a/b/c").is_short_github());
        assert!(!spec("repo").is_short_github());
    }

    #[test]
    fn empty_source_is_rejected() {
        assert!(CloneSpec::parse("   ").is_none());
    }

    #[test]
    fn clone_command_is_quoted() {
        let base = Path::new("/home/u/Proyectos");
        let dest = base.join("repo");
        let dest_s = dest.to_string_lossy();
        let q = |s: &str| Shell::Posix.quote(s);
        assert_eq!(
            spec("owner/repo").command_with(Shell::Posix, &dest, base),
            format!("mkdir -p /home/u/Proyectos && gh repo clone owner/repo {} && cd -- {}", q(&dest_s), q(&dest_s))
        );
        let cmd = spec("https://x.org/a b/r.git").command_with(Shell::Posix, &dest, base);
        assert!(cmd.contains("git clone -- 'https://x.org/a b/r.git' "));
        let cmd = spec("owner/repo").command_with(Shell::PowerShell, &dest, base);
        assert!(cmd.starts_with("New-Item -ItemType Directory -Force -Path "));
        assert!(cmd.contains("; if ($?) { gh repo clone owner/repo "));
        assert!(cmd.ends_with(&format!("Set-Location -LiteralPath {} }} }}", Shell::PowerShell.quote(&dest_s))));
    }

    #[test]
    fn login_command_per_shell() {
        assert!(login_command(Shell::Posix).ends_with("&& echo && echo '✔ Sesión iniciada. Vuelve con F6.'"));
        assert!(login_command(Shell::PowerShell).contains("if ($?) { Write-Host ''; "));
    }

    #[test]
    fn places_expand_and_shorten() {
        let places = Places::new(PathBuf::from("/home/u"), PathBuf::from("/home/u/Proyectos"));
        assert_eq!(places.expand("~"), PathBuf::from("/home/u"));
        assert_eq!(places.expand(" ~/x y "), PathBuf::from("/home/u/x y"));
        assert_eq!(places.expand("/tmp/a"), PathBuf::from("/tmp/a"));
        assert_eq!(places.short(Path::new("/home/u/Proyectos/a")), "~/Proyectos/a");
        assert_eq!(places.short(Path::new("/opt/a")), "/opt/a");
    }

    #[test]
    fn local_projects_are_sorted_and_skip_hidden() {
        let tmp = TempDir::new();
        let base = tmp.dir("base");
        std::fs::create_dir_all(base.join("Beta")).unwrap();
        std::fs::create_dir_all(base.join("alfa")).unwrap();
        std::fs::create_dir_all(base.join(".oculta")).unwrap();
        std::fs::write(base.join("archivo"), "x").unwrap();
        let places = Places::new(tmp.0.clone(), base.clone());
        assert_eq!(places.local_projects(), vec![base.join("alfa"), base.join("Beta")]);
    }

    #[test]
    fn repo_list_parses() {
        let text = "[{\"nameWithOwner\":\"a/b\",\"description\":\"hola\"},{\"nameWithOwner\":\"c/d\",\"description\":null}]";
        let repos = Repo::parse_list(text).unwrap();
        assert_eq!(repos.len(), 2);
        assert_eq!(repos[0], Repo { full_name: "a/b".into(), description: "hola".into() });
        assert_eq!(repos[1].description, "");
        assert!(Repo::parse_list("nope").is_none());
    }

    #[test]
    fn line_input_edits_unicode() {
        let mut input = LineInput::new("añb");
        input.handle(KeyCode::Left.into());
        input.handle(KeyCode::Backspace.into());
        assert_eq!(input.text(), "ab");
        input.insert_str("ñ\n");
        assert_eq!(input.text(), "añb");
    }
}
